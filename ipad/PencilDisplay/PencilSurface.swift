import AVFoundation
import PencilKit
import SwiftUI
import UIKit

struct PencilSurface: UIViewControllerRepresentable {
    let frame: UIImage
    let mode: InputMode
    let virtualPen: Bool
    let erasing: Bool
    let writingMode: Bool
    let connected: Bool
    let send: (PenSample) -> Void
    let onCycleMode: () -> Void

    func makeUIViewController(context: Context) -> PencilSurfaceController {
        PencilSurfaceController()
    }

    func updateUIViewController(_ controller: PencilSurfaceController, context: Context) {
        controller.pencilView.display(frame)
        controller.pencilView.send = send
        controller.pencilView.onCycleMode = onCycleMode
        controller.pencilView.virtualPen = virtualPen
        controller.pencilView.erasing = erasing
        controller.pencilView.mode = mode
        controller.pencilView.connected = connected
        controller.pencilView.writingMode = writingMode
    }
}

/// Defers all 4 iPadOS screen-edge system gestures so a resting wrist/palm
/// never accidentally swipes out of the drawing canvas.
final class PencilSurfaceController: UIViewController {
    let pencilView = PencilView()

    override func loadView() {
        view = pencilView
    }

    override var preferredScreenEdgesDeferringSystemGestures: UIRectEdge {
        .all
    }
}

private struct WritingStrokeIdentity: Hashable {
    let creationDate: Date
    let randomSeed: UInt32
}

final class PencilView: UIView, UIScribbleInteractionDelegate, UIGestureRecognizerDelegate, UIPencilInteractionDelegate, PKCanvasViewDelegate {
    private let imageView = UIImageView()
    private let video = AVSampleBufferDisplayLayer()
    private let writingCanvas = PKCanvasView()
    private let writingPicker = PKToolPicker()
    private let pencilInteraction = UIPencilInteraction()
    private var writingMirror = WritingMirror()
    private var writingApplyingDrawing = false
    private var writingDeferredSync = false
    private var writingStrokeIDs: [WritingStrokeIdentity: UUID] = [:]
    private let writingInk = CAShapeLayer()
    private let wetInk = CAShapeLayer()
    private var writingInkPath = UIBezierPath()
    private var wetState = WetInkState()
    private var wetPressure: CGFloat = 0
    private var writingPolicy = WritingModePolicy()
    private var updateLink: AnyObject?
    private var current: UIImage?

    func display(_ image: UIImage) {
        guard current !== image else { return }
        current = image
        updateWritingCanvasFrame()
        if let buffer = image.ciImage?.pixelBuffer {
            var format: CMVideoFormatDescription?
            var sample: CMSampleBuffer?
            var timing = CMSampleTimingInfo(duration: .invalid,
                presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
            if video.status == .failed || !video.isReadyForMoreMediaData { video.flush() }
            if CMVideoFormatDescriptionCreateForImageBuffer(allocator: nil, imageBuffer: buffer,
                formatDescriptionOut: &format) == noErr, let format,
               CMSampleBufferCreateReadyWithImageBuffer(allocator: nil, imageBuffer: buffer,
                formatDescription: format, sampleTiming: &timing, sampleBufferOut: &sample) == noErr, let sample {
                imageView.image = nil
                video.isHidden = false
                video.enqueue(sample)
                return
            }
        }
        if !video.isHidden { video.flushAndRemoveImage(); video.isHidden = true }
        imageView.image = image
    }
    var send: ((PenSample) -> Void)?
    var onCycleMode: (() -> Void)?

    /// Palm rejection thresholds: ignore wide palm contacts (>28pt) and
    /// suppress finger gestures for 1.2s after Apple Pencil activity.
    private let maxFingerRadius: CGFloat = 28.0
    private let writingGuardSeconds: TimeInterval = 1.2

    var virtualPen = false
    var connected = true {
        didSet {
            guard connected != oldValue, !connected else { return }
            releasePencil()
        }
    }
    var writingMode = false {
        didSet {
            guard writingMode != oldValue else { return }
            writingPolicy.active = writingMode
            releasePencil()
            releaseFingerDrag()
            clearWritingInk()
            hidePointerNow()
            updateWritingMode()
        }
    }
    var erasing = false {
        didSet {
            guard erasing != oldValue else { return }
            clearWetInk()
        }
    }
    var mode: InputMode = .smart {
        didSet {
            guard mode != oldValue else { return }
            releasePencil()
            releaseFingerDrag()
            hidePointerNow()
            updateFingerRecognizers()
        }
    }

    private var activePencil: UITouch?
    private var lastPoint: PenSample?
    private var lastFingerDragPoint: PenSample?
    private var lastPencilActivity: TimeInterval = 0
    private var lastScrollTranslationY: CGFloat = 0
    private var pointerPosition: CGPoint?
    private var pointerHideWorkItem: DispatchWorkItem?

    private let pointer = UIView()
    private let pointerDiameter: CGFloat = 18

    private lazy var singleTap: UITapGestureRecognizer = {
        let tap = UITapGestureRecognizer(target: self, action: #selector(handleSingleTap(_:)))
        tap.numberOfTouchesRequired = 1
        tap.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        tap.cancelsTouchesInView = false
        tap.delegate = self
        return tap
    }()

    private lazy var doubleTap: UITapGestureRecognizer = {
        let tap = UITapGestureRecognizer(target: self, action: #selector(handleTwoFingerTap(_:)))
        tap.numberOfTouchesRequired = 2
        tap.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        tap.cancelsTouchesInView = false
        tap.delegate = self
        return tap
    }()

    private lazy var dragGesture: UIPanGestureRecognizer = {
        let pan = UIPanGestureRecognizer(target: self, action: #selector(handleFingerDrag(_:)))
        pan.minimumNumberOfTouches = 1
        pan.maximumNumberOfTouches = 1
        pan.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        pan.cancelsTouchesInView = false
        pan.delegate = self
        return pan
    }()

    /// Two-finger vertical drag sends mouse wheel scroll in ALL modes (Smart, Pen, Mouse).
    private lazy var scrollGesture: UIPanGestureRecognizer = {
        let pan = UIPanGestureRecognizer(target: self, action: #selector(handleTwoFingerScroll(_:)))
        pan.minimumNumberOfTouches = 2
        pan.maximumNumberOfTouches = 2
        pan.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        pan.cancelsTouchesInView = false
        pan.delegate = self
        return pan
    }()

    init() {
        super.init(frame: .zero)
        backgroundColor = .black
        isMultipleTouchEnabled = true

        imageView.contentMode = .scaleAspectFit
        imageView.backgroundColor = .black
        addSubview(imageView)
        video.videoGravity = .resizeAspect
        video.isHidden = true
        imageView.layer.addSublayer(video)

        writingInk.fillColor = nil
        writingInk.strokeColor = UIColor.systemBlue.withAlphaComponent(0.85).cgColor
        writingInk.lineCap = .round
        writingInk.lineJoin = .round
        writingInk.lineWidth = 3
        writingInk.isHidden = true
        layer.addSublayer(writingInk)

        wetInk.fillColor = nil
        wetInk.strokeColor = UIColor.systemBlue.withAlphaComponent(0.85).cgColor
        wetInk.lineCap = .round
        wetInk.lineJoin = .round
        wetInk.lineWidth = 2
        wetInk.isHidden = true
        layer.addSublayer(wetInk)

        writingCanvas.isOpaque = false
        writingCanvas.backgroundColor = .clear
        writingCanvas.isScrollEnabled = false
        writingCanvas.contentInsetAdjustmentBehavior = .never
        writingCanvas.drawingPolicy = .pencilOnly
        writingCanvas.overrideUserInterfaceStyle = .light
        writingCanvas.delegate = self
        writingCanvas.isHidden = true
        writingCanvas.isUserInteractionEnabled = false
        writingCanvas.accessibilityLabel = "Live writing canvas"
        addSubview(writingCanvas)
        writingPicker.overrideUserInterfaceStyle = .light
        writingPicker.addObserver(writingCanvas)

        pointer.frame = CGRect(x: 0, y: 0, width: pointerDiameter, height: pointerDiameter)
        pointer.layer.cornerRadius = pointerDiameter / 2
        pointer.layer.borderWidth = 2
        pointer.layer.borderColor = UIColor.white.withAlphaComponent(0.9).cgColor
        pointer.backgroundColor = UIColor.systemBlue.withAlphaComponent(0.28)
        pointer.isHidden = true
        pointer.isUserInteractionEnabled = false
        addSubview(pointer)

        let scribble = UIScribbleInteraction(delegate: self)
        addInteraction(scribble)

        pencilInteraction.delegate = self
        addInteraction(pencilInteraction)
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleAppDidBecomeActive),
            name: UIApplication.didBecomeActiveNotification,
            object: nil
        )

        addGestureRecognizer(scrollGesture)
        updateFingerRecognizers()

        isAccessibilityElement = true
        accessibilityLabel = "Desktop drawing display"
    }

    deinit {
        NotificationCenter.default.removeObserver(self)
    }

    func scribbleInteraction(
        _ interaction: UIScribbleInteraction, shouldBeginAt location: CGPoint
    ) -> Bool {
        false
    }

    func pencilInteractionDidTap(_ interaction: UIPencilInteraction) {
        guard !writingMode else { return }
        onCycleMode?()
    }

    // MARK: - Palm Rejection (Radius + Writing Guard)

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        guard touch.type == .direct else { return false }
        if activePencil != nil { return false }
        let isTwoFingerScroll = (gestureRecognizer === scrollGesture)
        let now = ProcessInfo.processInfo.systemUptime
        let guardWindow = isTwoFingerScroll ? 0.25 : writingGuardSeconds
        if now - lastPencilActivity < guardWindow {
            return false
        }
        let radiusLimit: CGFloat = isTwoFingerScroll ? 45.0 : maxFingerRadius
        if touch.majorRadius > radiusLimit {
            return false
        }
        return true
    }

    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer,
        shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
    ) -> Bool {
        false
    }

    required init?(coder: NSCoder) {
        return nil
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if imageView.frame != bounds {
            releasePencil()
            releaseFingerDrag()
        }
        imageView.frame = bounds
        video.frame = imageView.bounds
        writingInk.frame = bounds
        wetInk.frame = bounds
        updateWritingCanvasFrame()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if #available(iOS 18.0, *) {
            if window != nil, updateLink == nil {
                let link = UIUpdateLink(view: self)
                link.wantsLowLatencyEventDispatch = true
                link.isEnabled = true
                updateLink = link
            } else if window == nil {
                (updateLink as? UIUpdateLink)?.isEnabled = false
                updateLink = nil
            }
        }
        if window != nil, writingMode {
            activateWritingCanvas()
        } else if window == nil {
            writingPicker.setVisible(false, forFirstResponder: writingCanvas)
            writingCanvas.resignFirstResponder()
        }
    }

    // MARK: - Pen input

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard !writingMode, writingPolicy.acceptsPenInput else { return }
        guard let touch = touches.first(where: { $0.type == .pencil }) else { return }
        if activePencil != nil { releasePencil() }
        let region = imageRegion
        guard !region.isEmpty, region.contains(touch.location(in: self)) else { return }
        lastPencilActivity = ProcessInfo.processInfo.systemUptime
        activePencil = touch
        beginWet(at: touch)
        publish(touch, phase: .down)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let touch = activePencil, touches.contains(touch) else { return }
        lastPencilActivity = ProcessInfo.processInfo.systemUptime
        if let samples = event?.coalescedTouches(for: touch), !samples.isEmpty {
            for sample in samples {
                publish(sample, phase: .move)
                appendWetActual(sample)
            }
        } else {
            publish(touch, phase: .move)
            appendWetActual(touch)
        }
        guard wetState.visible else { return }
        let predictedTouches = event?.predictedTouches(for: touch) as? [UITouch] ?? []
        let predicted = predictedTouches.map { touch in
            let point = touch.location(in: self)
            return WetInkPoint(x: Double(point.x), y: Double(point.y))
        }
        wetState.setPredicted(predicted)
        updateWetPath()
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let touch = activePencil, touches.contains(touch) else { return }
        lastPencilActivity = ProcessInfo.processInfo.systemUptime
        publish(touch, phase: .up)
        if wetState.visible {
            appendWetActual(touch)
            wetState.finish()
            commitWritingInk()
            clearWetInk()
        }
        activePencil = nil
        lastPoint = nil
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard activePencil != nil else { return }
        releasePencil()
    }

    private func publish(_ touch: UITouch, phase: PenSample.Phase) {
        guard !writingMode, writingPolicy.acceptsPenInput else { return }
        let location = touch.location(in: self)
        let region = imageRegion
        guard !region.isEmpty else { return }

        if phase == .up {
            hidePointerNow()
        } else {
            showPointer(at: location, autoHide: false)
        }

        let altitude = Double(touch.altitudeAngle)
        let direction = touch.azimuthUnitVector(in: self)
        let horizontal = cos(altitude)
        let vertical = sin(altitude)
        let pressure = touch.maximumPossibleForce > 0 ? touch.force / touch.maximumPossibleForce : 0

        let point = PenSample(
            phase: phase,
            x: unit((location.x - region.minX) / region.width),
            y: unit((location.y - region.minY) / region.height),
            pressure: phase == .up ? 0 : unit(pressure),
            tilt_x: clampTilt(atan2(Double(direction.dx) * horizontal, vertical) * 180 / .pi),
            tilt_y: clampTilt(atan2(Double(direction.dy) * horizontal, vertical) * 180 / .pi),
            overlay: writingPolicy.overlay
        )
        lastPoint = point
        send?(point)
    }

    private func releasePencil() {
        if var point = lastPoint, activePencil != nil {
            point.phase = .up
            point.pressure = 0
            send?(point)
        }
        activePencil = nil
        lastPoint = nil
        hidePointerNow()
        clearWetInk()
    }

    // MARK: - Wet ink

    private func beginWet(at touch: UITouch) {
        wetPressure = pressure(for: touch)
        let point = touch.location(in: self)
        wetState.begin(at: WetInkPoint(x: Double(point.x), y: Double(point.y)))
        wetInk.isHidden = false
        updateWetPath()
    }

    private func appendWetActual(_ touch: UITouch) {
        guard wetState.visible else { return }
        wetPressure = pressure(for: touch)
        let point = touch.location(in: self)
        wetState.appendActual(WetInkPoint(x: Double(point.x), y: Double(point.y)))
    }

    private func updateWetPath() {
        let points = wetState.renderedPoints
        let path = UIBezierPath()
        if let first = points.first {
            let start = CGPoint(x: CGFloat(first.x), y: CGFloat(first.y))
            path.move(to: start)
            if points.count == 1 {
                path.addLine(to: CGPoint(x: start.x + 0.01, y: start.y))
            } else {
                for point in points.dropFirst() {
                    path.addLine(to: CGPoint(x: CGFloat(point.x), y: CGFloat(point.y)))
                }
            }
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        wetInk.path = path.cgPath
        wetInk.lineWidth = 2 + 4 * wetPressure
        CATransaction.commit()
    }

    private func commitWritingInk() {
        let points = wetState.actual
        guard let first = points.first else { return }
        let start = CGPoint(x: CGFloat(first.x), y: CGFloat(first.y))
        writingInkPath.move(to: start)
        if points.count == 1 {
            writingInkPath.addLine(to: CGPoint(x: start.x + 0.01, y: start.y))
        } else {
            for point in points.dropFirst() {
                writingInkPath.addLine(to: CGPoint(x: CGFloat(point.x), y: CGFloat(point.y)))
            }
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        writingInk.path = writingInkPath.cgPath
        writingInk.isHidden = false
        CATransaction.commit()
    }

    private func clearWritingInk() {
        writingInkPath = UIBezierPath()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        writingInk.path = nil
        writingInk.isHidden = true
        CATransaction.commit()
        clearWetInk()
    }

    private func clearWetInk() {
        wetState.clear()
        wetInk.path = nil
        wetInk.isHidden = true
    }

    private func pressure(for touch: UITouch) -> CGFloat {
        guard touch.maximumPossibleForce > 0 else { return 0 }
        return min(1, max(0, touch.force / touch.maximumPossibleForce))
    }

    // MARK: - Pointer indicator

    private func showPointer(at location: CGPoint, autoHide: Bool) {
        pointerHideWorkItem?.cancel()
        pointerHideWorkItem = nil
        pointer.isHidden = false
        pointer.center = location
        pointerPosition = location
        if autoHide {
            let item = DispatchWorkItem { [weak self] in
                self?.pointer.isHidden = true
            }
            pointerHideWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.35, execute: item)
        }
    }

    private func hidePointerNow() {
        pointerHideWorkItem?.cancel()
        pointerHideWorkItem = nil
        pointer.isHidden = true
    }

    // MARK: - Finger gestures (Mouse mode + 2-finger scroll in all modes)

    private func updateFingerRecognizers() {
        let mouseRecognizers: [UIGestureRecognizer] = [singleTap, doubleTap, dragGesture]
        for recognizer in mouseRecognizers {
            if mode == .tap, !writingMode {
                addGestureRecognizer(recognizer)
            } else {
                removeGestureRecognizer(recognizer)
            }
        }
        scrollGesture.isEnabled = !writingMode
    }

    @objc private func handleSingleTap(_ gesture: UITapGestureRecognizer) {
        click(.left, at: gesture.location(in: self))
    }

    @objc private func handleTwoFingerTap(_ gesture: UITapGestureRecognizer) {
        click(.right, at: gesture.location(in: self))
    }

    @objc private func handleTwoFingerScroll(_ gesture: UIPanGestureRecognizer) {
        guard activePencil == nil else { return }
        let region = imageRegion
        guard !region.isEmpty else { return }
        let location = gesture.location(in: self)

        switch gesture.state {
        case .began:
            lastScrollTranslationY = 0
        case .changed:
            let translationY = gesture.translation(in: self).y
            let deltaPt = translationY - lastScrollTranslationY
            guard abs(deltaPt) >= 3 else { return }
            lastScrollTranslationY = translationY
            // Natural-feeling scroll: dragging two fingers down scrolls page up (+wheel)
            let notches = max(-10.0, min(10.0, Double(deltaPt) / 28.0))
            send?(
                PenSample(
                    phase: .move,
                    x: unit((location.x - region.minX) / region.width),
                    y: unit((location.y - region.minY) / region.height),
                    pressure: 0,
                    tilt_x: 0,
                    tilt_y: 0,
                    click: .scroll,
                    scroll_y: notches
                )
            )
        case .ended, .cancelled, .failed:
            lastScrollTranslationY = 0
        default:
            break
        }
    }

    @objc private func handleFingerDrag(_ gesture: UIPanGestureRecognizer) {
        guard activePencil == nil else { return }
        let location = gesture.location(in: self)
        let region = imageRegion
        guard !region.isEmpty else { return }

        let phase: PenSample.Phase
        switch gesture.state {
        case .began:
            guard region.contains(location) else { return }
            phase = .down
            showPointer(at: location, autoHide: false)
        case .changed:
            guard lastFingerDragPoint != nil else { return }
            phase = .move
            showPointer(at: location, autoHide: false)
        case .ended, .cancelled, .failed:
            guard lastFingerDragPoint != nil else {
                hidePointerNow()
                return
            }
            phase = .up
            hidePointerNow()
        default:
            return
        }

        let point = PenSample(
            phase: phase,
            x: unit((location.x - region.minX) / region.width),
            y: unit((location.y - region.minY) / region.height),
            pressure: 0,
            tilt_x: 0,
            tilt_y: 0,
            click: .drag
        )
        if phase == .up {
            lastFingerDragPoint = nil
        } else {
            lastFingerDragPoint = point
        }
        send?(point)
    }

    private func releaseFingerDrag() {
        if var point = lastFingerDragPoint {
            point.phase = .up
            point.click = .drag
            send?(point)
        }
        lastFingerDragPoint = nil
    }

    private func click(_ button: PenSample.Click, at location: CGPoint) {
        let region = imageRegion
        guard !region.isEmpty, region.contains(location) else { return }
        guard activePencil == nil else { return }

        showPointer(at: location, autoHide: true)

        send?(
            PenSample(
                phase: .down,
                x: unit((location.x - region.minX) / region.width),
                y: unit((location.y - region.minY) / region.height),
                pressure: 0,
                tilt_x: 0,
                tilt_y: 0,
                click: button
            )
        )
    }

    // MARK: - Live writing canvas

    private func updateWritingMode() {
        updateWritingCanvasFrame()
        updateFingerRecognizers()
        pencilInteraction.isEnabled = !writingMode
        if writingMode {
            writingApplyingDrawing = true
            writingCanvas.drawing = PKDrawing()
            writingApplyingDrawing = false
            writingMirror.reset()
            writingStrokeIDs.removeAll()
            writingDeferredSync = false
            writingCanvas.isHidden = false
            writingCanvas.isUserInteractionEnabled = true
            if window != nil {
                activateWritingCanvas()
            }
        } else {
            writingPicker.setVisible(false, forFirstResponder: writingCanvas)
            writingCanvas.resignFirstResponder()
            writingCanvas.isUserInteractionEnabled = false
            writingCanvas.isHidden = true
            writingApplyingDrawing = true
            writingCanvas.drawing = PKDrawing()
            writingApplyingDrawing = false
            writingMirror.reset()
            writingStrokeIDs.removeAll()
            writingDeferredSync = false
        }
    }

    private func updateWritingCanvasFrame() {
        let region = imageRegion
        guard !region.isEmpty, writingCanvas.frame != region else { return }
        writingCanvas.frame = region
        writingCanvas.contentSize = region.size
    }

    private func activateWritingCanvas() {
        guard writingMode, window != nil else { return }
        updateWritingCanvasFrame()
        writingCanvas.isHidden = false
        writingCanvas.isUserInteractionEnabled = true
        writingPicker.setVisible(true, forFirstResponder: writingCanvas)
        writingCanvas.becomeFirstResponder()
    }

    @objc private func handleAppDidBecomeActive() {
        guard writingMode else { return }
        activateWritingCanvas()
    }

    private func currentWritingStrokes() -> [WritingStroke] {
        let canvasWidth = max(Double(writingCanvas.bounds.width), 1)
        return writingCanvas.drawing.strokes.map { stroke in
            let samples = Array(stroke.path.interpolatedPoints(by: .distance(2)))
            let points = samples.map { point -> AnnotationMirrorPoint in
                let location = point.location.applying(stroke.transform)
                return AnnotationMirrorPoint(
                    x: Double(location.x),
                    y: Double(location.y),
                    force: Double(point.force)
                )
            }
            let maxWidth = samples.map { Double($0.size.width) }.max() ?? 4
            let style = writingStyle(for: stroke, maxWidth: maxWidth, canvasWidth: canvasWidth)
            return WritingStroke(id: writingStrokeID(stroke), style: style, points: points)
        }
    }

    private func writingStyle(
        for stroke: PKStroke,
        maxWidth: Double,
        canvasWidth: Double
    ) -> PenSample.InkStyle {
        let color = stroke.ink.color.resolvedColor(with: traitCollection)
        var red: CGFloat = 0
        var green: CGFloat = 0
        var blue: CGFloat = 0
        var alpha: CGFloat = 1
        if !color.getRed(&red, green: &green, blue: &blue, alpha: &alpha) {
            red = 0
            green = 0
            blue = 0
        }
        func byte(_ value: CGFloat) -> UInt32 {
            UInt32(max(0, min(255, (value * 255).rounded())))
        }
        let rgb = (byte(red) << 16) | (byte(green) << 8) | byte(blue)
        let inkType = stroke.ink.inkType
        let tool: PenSample.InkTool
        if inkType == .marker {
            tool = .marker
        } else if inkType == .pencil {
            tool = .pencil
        } else {
            tool = .pen
        }
        let width = max(0.001, min(0.25, maxWidth / canvasWidth))
        let opacity = tool == .marker ? 0.45 : Double(alpha)
        return PenSample.InkStyle(color: rgb, width: width, opacity: opacity, tool: tool)
    }

    private func writingStrokeID(_ stroke: PKStroke) -> UUID {
        let key = WritingStrokeIdentity(
            creationDate: stroke.path.creationDate,
            randomSeed: stroke.randomSeed
        )
        if let id = writingStrokeIDs[key] { return id }
        let id = UUID()
        writingStrokeIDs[key] = id
        return id
    }

    private func sendWritingSamples(_ samples: [PenSample]) {
        for sample in samples { send?(sample) }
    }

    func canvasViewDidBeginUsingTool(_ canvasView: PKCanvasView) {
        guard writingMode else { return }
        writingDeferredSync = !(canvasView.tool is PKInkingTool)
    }

    func canvasViewDrawingDidChange(_ canvasView: PKCanvasView) {
        guard writingMode, !writingApplyingDrawing, !writingDeferredSync else { return }
        let width = Double(canvasView.bounds.width)
        let height = Double(canvasView.bounds.height)
        guard width > 0, height > 0 else { return }
        sendWritingSamples(
            writingMirror.update(
                strokes: currentWritingStrokes(),
                canvasWidth: width,
                canvasHeight: height
            )
        )
    }

    func canvasViewDidEndUsingTool(_ canvasView: PKCanvasView) {
        guard writingMode, !writingApplyingDrawing else { return }
        let width = Double(canvasView.bounds.width)
        let height = Double(canvasView.bounds.height)
        guard width > 0, height > 0 else { return }
        if writingDeferredSync {
            writingDeferredSync = false
            sendWritingSamples(
                writingMirror.rebuild(
                    strokes: currentWritingStrokes(),
                    canvasWidth: width,
                    canvasHeight: height
                )
            )
        } else {
            sendWritingSamples(
                writingMirror.finish(canvasWidth: width, canvasHeight: height)
            )
        }
    }

    // MARK: - Geometry

    private var imageRegion: CGRect {
        guard let image = current else { return .zero }
        return AVMakeRect(aspectRatio: image.size, insideRect: bounds)
    }

    private func unit(_ value: CGFloat) -> Double {
        guard value.isFinite else { return 0 }
        return min(1, max(0, Double(value)))
    }

    private func clampTilt(_ degrees: Double) -> Double {
        guard degrees.isFinite else { return 0 }
        return min(90, max(-90, degrees))
    }
}
