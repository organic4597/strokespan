import AVFoundation
import SwiftUI
import UIKit

struct PencilSurface: UIViewRepresentable {
    let frame: UIImage
    let mode: InputMode
    let send: (PenSample) -> Void

    func makeUIView(context: Context) -> PencilView {
        PencilView()
    }

    func updateUIView(_ view: PencilView, context: Context) {
        view.imageView.image = frame
        view.send = send
        view.mode = mode
    }
}

final class PencilView: UIView, UIScribbleInteractionDelegate {
    let imageView = UIImageView()
    var send: ((PenSample) -> Void)?

    /// Switching to `.pen` removes the finger recognizers entirely, so a palm
    /// resting on the screen cannot produce a click.
    var mode: InputMode = .pen {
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
    private var pointerPosition: CGPoint?
    private var pointerHideWorkItem: DispatchWorkItem?

    private let pointer = UIView()
    private let pointerDiameter: CGFloat = 18

    private lazy var dragGesture: UIPanGestureRecognizer = {
        let pan = UIPanGestureRecognizer(target: self, action: #selector(handleFingerDrag(_:)))
        pan.minimumNumberOfTouches = 1
        pan.maximumNumberOfTouches = 1
        pan.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        pan.cancelsTouchesInView = false
        return pan
    }()

    private lazy var singleTap: UITapGestureRecognizer = {
        let tap = UITapGestureRecognizer(target: self, action: #selector(handleSingleTap(_:)))
        tap.numberOfTouchesRequired = 1
        tap.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        tap.cancelsTouchesInView = false
        return tap
    }()

    private lazy var doubleTap: UITapGestureRecognizer = {
        let tap = UITapGestureRecognizer(target: self, action: #selector(handleTwoFingerTap(_:)))
        tap.numberOfTouchesRequired = 2
        tap.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        tap.cancelsTouchesInView = false
        return tap
    }()

    init() {
        super.init(frame: .zero)
        backgroundColor = .black
        isMultipleTouchEnabled = true
        imageView.contentMode = .scaleAspectFit
        imageView.isUserInteractionEnabled = false
        addSubview(imageView)

        pointer.frame = CGRect(
            origin: .zero, size: CGSize(width: pointerDiameter, height: pointerDiameter)
        )
        pointer.layer.cornerRadius = pointerDiameter / 2
        pointer.layer.borderWidth = 1.5
        pointer.layer.borderColor = UIColor.white.withAlphaComponent(0.9).cgColor
        pointer.backgroundColor = UIColor.black.withAlphaComponent(0.25)
        pointer.layer.shadowColor = UIColor.black.cgColor
        pointer.layer.shadowOpacity = 0.6
        pointer.layer.shadowRadius = 2
        pointer.layer.shadowOffset = .zero
        pointer.isUserInteractionEnabled = false
        pointer.isHidden = true
        addSubview(pointer)

        addInteraction(UIScribbleInteraction(delegate: self))
        isAccessibilityElement = true
        accessibilityLabel = "Windows drawing display"
    }

    func scribbleInteraction(
        _ interaction: UIScribbleInteraction, shouldBeginAt location: CGPoint
    ) -> Bool {
        false
    }

    required init?(coder: NSCoder) {
        return nil
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if imageView.frame != bounds { releasePencil() }
        imageView.frame = bounds
    }

    // MARK: - Pen input

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard activePencil == nil, let touch = touches.first(where: { $0.type == .pencil })
        else { return }
        let region = imageRegion
        guard !region.isEmpty, region.contains(touch.location(in: self)) else { return }
        activePencil = touch
        publish(touch, phase: .down)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let touch = activePencil, touches.contains(touch) else { return }
        publish(touch, phase: .move)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let touch = activePencil, touches.contains(touch) else { return }
        publish(touch, phase: .up)
        activePencil = nil
        lastPoint = nil
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let touch = activePencil, touches.contains(touch) else { return }
        releasePencil()
    }

    private func publish(_ touch: UITouch, phase: PenSample.Phase) {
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
        let isMouseMode = mode == .tap
        let point = PenSample(
            phase: phase,
            x: unit((location.x - region.minX) / region.width),
            y: unit((location.y - region.minY) / region.height),
            pressure: (phase == .up || isMouseMode) ? 0 : unit(pressure),
            tilt_x: isMouseMode ? 0 : clampTilt(atan2(Double(direction.dx) * horizontal, vertical) * 180 / .pi),
            tilt_y: isMouseMode ? 0 : clampTilt(atan2(Double(direction.dy) * horizontal, vertical) * 180 / .pi),
            click: isMouseMode ? .drag : nil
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
        pointer.isHidden = true
    }

    // MARK: - Tap input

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

    private func updateFingerRecognizers() {
        let recognizers: [UIGestureRecognizer] = [singleTap, doubleTap, dragGesture]
        for recognizer in recognizers {
            if mode == .tap {
                addGestureRecognizer(recognizer)
            } else {
                removeGestureRecognizer(recognizer)
            }
        }
    }

    @objc private func handleSingleTap(_ gesture: UITapGestureRecognizer) {
        click(.left, at: gesture.location(in: self))
    }

    @objc private func handleTwoFingerTap(_ gesture: UITapGestureRecognizer) {
        click(.right, at: gesture.location(in: self))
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

    // MARK: - Geometry

    private var imageRegion: CGRect {
        guard let image = imageView.image else { return .zero }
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
