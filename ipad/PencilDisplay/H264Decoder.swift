import AVFoundation
import CoreImage
import UIKit
import VideoToolbox

final class H264Decoder {
    static var codecs: [String] {
        var list = [String]()
        if VTIsHardwareDecodeSupported(kCMVideoCodecType_H264) { list.append("h264") }
        if VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC) { list.append("hevc") }
        return list
    }

    private let codec: VideoCodec
    private var sequence = VideoSequence()
    private var parameters = [Data]()
    private var format: CMVideoFormatDescription?
    private var session: VTDecompressionSession?
    private var requested = false
    private var failed = false
    private let queue = DispatchQueue(label: "StrokeSpan.video", qos: .userInteractive)
    private let slots = DispatchSemaphore(value: 3)
    private let deliver: @MainActor (UIImage, Int) -> Void
    private let control: @MainActor (String) -> Void

    init(codec: VideoCodec, deliver: @escaping @MainActor (UIImage, Int) -> Void,
         control: @escaping @MainActor (String) -> Void) {
        self.codec = codec
        self.deliver = deliver
        self.control = control
    }

    deinit { if let session { VTDecompressionSessionInvalidate(session) } }

    private let lossPending = DispatchSemaphore(value: 1)

    private func requestIDR() {
        guard !failed, !requested else { return }
        requested = true
        sequence = VideoSequence()
        Task { @MainActor [weak self] in self?.control("video:idr") }
    }

    func submit(_ data: Data) {
        guard slots.wait(timeout: .now()) == .success else {
            if lossPending.wait(timeout: .now()) == .success {
                queue.async { [weak self] in
                    self?.requestIDR()
                    self?.lossPending.signal()
                }
            }
            return
        }
        queue.async { [weak self] in
            guard let self else { return }
            let start = CACurrentMediaTime()
            guard !self.failed else { self.slots.signal(); return }
            guard let packet = VideoPacket(data, codec: self.codec) else {
                self.slots.signal(); self.fallback(); return
            }
            guard self.sequence.accept(packet) else {
                self.slots.signal()
                self.requestIDR()
                return
            }
            self.requested = false
            guard let image = self.decode(packet) else {
                self.slots.signal(); self.fallback(); return
            }
            let ms = Int((CACurrentMediaTime() - start) * 1000)
            DispatchQueue.main.async { [weak self] in
                self?.deliver(image, ms)
                self?.slots.signal()
            }
        }
    }

    private func fallback() {
        failed = true
        Task { @MainActor [weak self] in self?.control("video:jpeg") }
    }

    private func configure(_ sets: [Data]) -> Bool {
        guard parameters != sets || session == nil else { return true }
        let storage = sets.map { $0 as NSData }
        let sizes = storage.map { $0.length }
        let pointers = storage.map { $0.bytes.assumingMemoryBound(to: UInt8.self) }
        var desc: CMFormatDescription?
        let status = withExtendedLifetime(storage) {
            if codec == .h264 {
                return CMVideoFormatDescriptionCreateFromH264ParameterSets(allocator: nil,
                    parameterSetCount: sets.count, parameterSetPointers: pointers,
                    parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &desc)
            }
            return CMVideoFormatDescriptionCreateFromHEVCParameterSets(allocator: nil,
                parameterSetCount: sets.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, extensions: nil, formatDescriptionOut: &desc)
        }
        guard status == noErr, let desc else { return false }
        let size = CMVideoFormatDescriptionGetDimensions(desc)
        guard size.width > 0, size.height > 0, size.width <= 4096, size.height <= 4096 else { return false }
        if let session { VTDecompressionSessionInvalidate(session) }
        session = nil
        let attributes = [kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any]] as CFDictionary
        guard VTDecompressionSessionCreate(allocator: nil, formatDescription: desc,
            decoderSpecification: nil, imageBufferAttributes: attributes, outputCallback: nil,
            decompressionSessionOut: &session) == noErr else { return false }
        format = desc
        parameters = sets
        return true
    }

    private func decode(_ packet: VideoPacket) -> UIImage? {
        let types: [UInt8] = codec == .h264 ? [7,8] : [32,33,34]
        var sets = [UInt8:Data]()
        var payload = Data()
        var idr = false
        for nal in packet.nals {
            let type = codec == .h264 ? nal[0] & 31 : (nal[0] >> 1) & 63
            if types.contains(type) { sets[type] = nal; continue }
            if codec == .h264 ? type == 5 : (type == 19 || type == 20) { idr = true }
            var length = UInt32(nal.count).bigEndian
            withUnsafeBytes(of: &length) { payload.append(contentsOf: $0) }
            payload.append(nal)
        }
        guard idr == (packet.flags & 1 != 0), !payload.isEmpty else { return nil }
        if idr {
            guard sets.count == types.count, configure(types.compactMap { sets[$0] }) else { return nil }
        }
        guard let session, let format, packet.ptsUS <= UInt64(Int64.max) else { return nil }
        var block: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil,
            blockLength: payload.count, blockAllocator: nil, customBlockSource: nil, offsetToData: 0,
            dataLength: payload.count, flags: 0, blockBufferOut: &block) == noErr, let block,
            payload.withUnsafeBytes({ CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block,
                offsetIntoDestination: 0, dataLength: $0.count) }) == noErr else { return nil }
        var timing = CMSampleTimingInfo(duration: .invalid,
            presentationTimeStamp: CMTime(value: Int64(packet.ptsUS), timescale: 1_000_000), decodeTimeStamp: .invalid)
        var count = payload.count
        var sample: CMSampleBuffer?
        guard CMSampleBufferCreateReady(allocator: nil, dataBuffer: block, formatDescription: format,
            sampleCount: 1, sampleTimingEntryCount: 1, sampleTimingArray: &timing,
            sampleSizeEntryCount: 1, sampleSizeArray: &count, sampleBufferOut: &sample) == noErr,
            let sample else { return nil }
        // No asynchronous decompression or frame reordering on this serial queue.
        var decoded: UIImage?
        let result = VTDecompressionSessionDecodeFrame(session, sampleBuffer: sample, flags: [],
            infoFlagsOut: nil) { status, _, buffer, _, _ in
            if status == noErr, let buffer { decoded = UIImage(ciImage: CIImage(cvPixelBuffer: buffer)) }
        }
        return result == noErr ? decoded : nil
    }
}

// Each connection owns one decoder and calls submit serially from its receive loop.
final class StreamDecoder {
    private var hardware: H264Decoder?
    private var jpeg: LatestFrameDecoder<UIImage?>?
    private var selected = false
    private let control: @MainActor (String) -> Void
    private let deliver: @MainActor @Sendable (UIImage?, Int) -> Void

    init(control: @escaping @MainActor (String) -> Void,
         deliver: @escaping @MainActor @Sendable (UIImage?, Int) -> Void) {
        self.control = control
        self.deliver = deliver
    }

    func submit(_ data: Data) {
        if !selected, jpeg == nil, data.count == 8, data.starts(with: "VSEL".utf8),
           let codec = VideoCodec(rawValue: String(decoding: data.suffix(4), as: UTF8.self)) {
            selected = true
            guard H264Decoder.codecs.contains(codec.rawValue) else { Task { @MainActor [control] in control("video:jpeg") }; return }
            hardware = H264Decoder(codec: codec, deliver: { [weak self] image, ms in
                self?.deliver(image, ms)
            }, control: control)
        } else if data.starts(with: "VID1".utf8) {
            hardware?.submit(data)
        } else {
            hardware = nil
            if jpeg == nil { jpeg = LatestFrameDecoder(deliver: deliver) }
            jpeg?.submit(data)
        }
    }
}
