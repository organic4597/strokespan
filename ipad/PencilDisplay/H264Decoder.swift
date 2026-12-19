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
    private let latest = LatestDecodedFrame<(CVPixelBuffer, Int)>()
    private let slots = DispatchSemaphore(value: 3)
    private let wifiSlots = WiFiDecodeSlots()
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

    private func lostFrame() {
        guard lossPending.wait(timeout: .now()) == .success else { return }
        queue.async { [weak self] in
            self?.requestIDR()
            self?.lossPending.signal()
        }
    }

    func submit(_ data: Data) {
        guard slots.wait(timeout: .now()) == .success else { lostFrame(); return }
        schedule(data) { [slots] in slots.signal() }
    }

    func submitWiFi(_ data: Data) async {
        guard await wifiSlots.acquire() else {
            if !Task.isCancelled { lostFrame() }
            return
        }
        schedule(data) { [wifiSlots] in wifiSlots.release() }
    }

    private func schedule(_ data: Data, release: @escaping @Sendable () -> Void) {
        queue.async { [weak self] in
            defer { release() }
            guard let self else { return }
            let start = CACurrentMediaTime()
            guard !self.failed else { return }
            guard let packet = VideoPacket(data, codec: self.codec) else { self.fallback(); return }
            guard self.sequence.accept(packet) else { self.requestIDR(); return }
            self.requested = false
            guard let buffer = self.decode(packet) else { self.fallback(); return }
            let ms = Int((CACurrentMediaTime() - start) * 1000)
            guard self.latest.offer((buffer, ms)) else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, let (pixelBuffer, latency) = self.latest.take() else { return }
                self.deliver(UIImage(ciImage: CIImage(cvPixelBuffer: pixelBuffer)), latency)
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

    private func decode(_ packet: VideoPacket) -> CVPixelBuffer? {
        guard packet.sampleSize > 0 else { return nil }
        if packet.flags & 1 != 0 {
            let types: [UInt8] = codec == .h264 ? [7,8] : [32,33,34]
            // Session parameters outlive the packet; detach only these small slices.
            let sets = types.compactMap { packet.parameterSets[$0] }.map { $0.subdata(in: $0.indices) }
            guard sets.count == types.count, configure(sets) else { return nil }
        }
        guard let session, let format, packet.ptsUS <= UInt64(Int64.max) else { return nil }
        var count = packet.sampleSize
        var block: CMBlockBuffer?
        var pointer: UnsafeMutablePointer<CChar>?
        var contiguous = 0
        guard CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil,
            blockLength: count, blockAllocator: nil, customBlockSource: nil, offsetToData: 0,
            dataLength: count, flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block) == noErr,
            let block, CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: &contiguous,
                totalLengthOut: nil, dataPointerOut: &pointer) == noErr, contiguous == count, let pointer else { return nil }
        packet.writeSample(to: UnsafeMutableRawBufferPointer(start: pointer, count: count))
        var timing = CMSampleTimingInfo(duration: .invalid,
            presentationTimeStamp: CMTime(value: Int64(packet.ptsUS), timescale: 1_000_000), decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        guard CMSampleBufferCreateReady(allocator: nil, dataBuffer: block, formatDescription: format,
            sampleCount: 1, sampleTimingEntryCount: 1, sampleTimingArray: &timing,
            sampleSizeEntryCount: 1, sampleSizeArray: &count, sampleBufferOut: &sample) == noErr,
            let sample else { return nil }
        // No asynchronous decompression or frame reordering on this serial queue.
        var decoded: CVPixelBuffer?
        let result = VTDecompressionSessionDecodeFrame(session, sampleBuffer: sample, flags: [],
            infoFlagsOut: nil) { status, _, buffer, _, _ in
            if status == noErr { decoded = buffer }
        }
        return result == noErr ? decoded : nil
    }
}

// Each connection owns one decoder and calls submit serially from its receive loop.
final class StreamDecoder {
    private var hardware: H264Decoder?
    private var jpeg: LatestFrameDecoder<UIImage?>?
    private var selectedCodec: String?
    private let control: @MainActor (String) -> Void
    private let deliver: @MainActor @Sendable (UIImage?, Int) -> Void

    init(control: @escaping @MainActor (String) -> Void,
         deliver: @escaping @MainActor @Sendable (UIImage?, Int) -> Void) {
        self.control = control
        self.deliver = deliver
    }

    func submitWiFi(_ data: Data) async {
        if let hardware, data.starts(with: "VID1".utf8) {
            await hardware.submitWiFi(data)
        } else {
            submit(data)
        }
    }

    func submit(_ data: Data) {
        if data.count == 8, data.starts(with: "VSEL".utf8),
           let codec = VideoCodec(rawValue: String(decoding: data.suffix(4), as: UTF8.self)) {
            guard H264Decoder.codecs.contains(codec.rawValue) else {
                hardware = nil
                selectedCodec = nil
                Task { @MainActor [control] in control("video:jpeg") }
                return
            }
            // Encoder restarts after a viewport rotation announce the same codec again.
            if selectedCodec == codec.rawValue, hardware != nil { return }
            selectedCodec = codec.rawValue
            jpeg = nil
            hardware = H264Decoder(codec: codec, deliver: { [weak self] image, ms in
                self?.deliver(image, ms)
            }, control: control)
        } else if data.starts(with: "VID1".utf8) {
            hardware?.submit(data)
        } else {
            hardware = nil
            selectedCodec = nil
            if jpeg == nil { jpeg = LatestFrameDecoder(deliver: deliver) }
            jpeg?.submit(data)
        }
    }
}
