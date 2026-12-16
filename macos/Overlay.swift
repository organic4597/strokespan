import AppKit
import CoreGraphics

@MainActor final class OverlayView: NSView {
    private struct Stroke {
        var points: [NSPoint]
        var width: CGFloat
        var color: NSColor
    }

    private var strokes: [Stroke] = []

    override var isFlipped: Bool { true }

    func add(_ point: NSPoint, phase: Int32, pressure: Double,
             color: UInt32, width: Double, opacity: Double) {
        let lineWidth: CGFloat = width > 0
            ? max(2, CGFloat(width) * bounds.width)
            : 2 + 6 * CGFloat(max(0, min(1, pressure)))
        let alpha: CGFloat = width > 0 ? CGFloat(max(0, min(1, opacity))) : 1
        let strokeColor = NSColor(
            calibratedRed: CGFloat((color >> 16) & 0xff) / 255,
            green: CGFloat((color >> 8) & 0xff) / 255,
            blue: CGFloat(color & 0xff) / 255,
            alpha: alpha
        )
        switch phase {
        case 0:
            strokes.append(Stroke(points: [point], width: lineWidth, color: strokeColor))
        case 1:
            if strokes.isEmpty {
                strokes.append(Stroke(points: [point], width: lineWidth, color: strokeColor))
            } else {
                strokes[strokes.count - 1].points.append(point)
            }
        case 2:
            if !strokes.isEmpty { strokes[strokes.count - 1].points.append(point) }
        default:
            break
        }
        needsDisplay = true
    }

    func clear() {
        strokes.removeAll()
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.clear.setFill()
        bounds.fill(using: .copy)
        for stroke in strokes { drawStroke(stroke) }
    }

    private func drawStroke(_ stroke: Stroke) {
        guard let first = stroke.points.first else { return }
        if stroke.points.count == 1 {
            let radius = stroke.width / 2
            stroke.color.setFill()
            NSBezierPath(ovalIn: CGRect(x: first.x - radius, y: first.y - radius,
                                        width: stroke.width, height: stroke.width)).fill()
            return
        }
        stroke.color.setStroke()
        let path = NSBezierPath()
        path.lineWidth = stroke.width
        path.lineCapStyle = .round
        path.lineJoinStyle = .round
        path.move(to: first)
        for point in stroke.points.dropFirst() { path.line(to: point) }
        path.stroke()
    }
}

@MainActor final class OverlayController {
    static let shared = OverlayController()

    private var window: NSWindow?
    private let view = OverlayView()

    func begin(displayID: UInt32) {
        let screen = NSScreen.screens.first { screen in
            (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? UInt32) == displayID
        } ?? NSScreen.main
        guard let screen else { return }
        if window == nil {
            let window = NSWindow(
                contentRect: screen.frame,
                styleMask: .borderless,
                backing: .buffered,
                defer: false
            )
            window.isOpaque = false
            window.backgroundColor = .clear
            window.hasShadow = false
            window.ignoresMouseEvents = true
            window.level = .screenSaver
            window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
            window.sharingType = .none
            window.isReleasedWhenClosed = false
            window.contentView = view
            self.window = window
        }
        view.frame = CGRect(origin: .zero, size: screen.frame.size)
        view.clear()
        window?.setFrame(screen.frame, display: true)
        window?.orderFrontRegardless()
    }

    func stroke(x: Double, y: Double, phase: Int32, pressure: Double,
                color: UInt32, width: Double, opacity: Double) {
        guard let window else { return }
        let point = NSPoint(x: x * window.frame.width, y: y * window.frame.height)
        view.add(point, phase: phase, pressure: pressure,
                 color: color, width: width, opacity: opacity)
        if !window.isVisible { window.orderFrontRegardless() }
    }

    func clear() {
        view.clear()
        window?.orderOut(nil)
    }

    func end() {
        window?.orderOut(nil)
        window?.close()
        window = nil
        view.clear()
    }
}

func installOverlayCallbacks() {
    let begin: @convention(c) (UInt32) -> Void = { display in
        DispatchQueue.main.async { OverlayController.shared.begin(displayID: display) }
    }
    let stroke: @convention(c) (Double, Double, Int32, Double, UInt32, Double, Double) -> Void =
        { x, y, phase, pressure, color, width, opacity in
            DispatchQueue.main.async {
                OverlayController.shared.stroke(x: x, y: y, phase: phase, pressure: pressure,
                                                color: color, width: width, opacity: opacity)
            }
        }
    let clear: @convention(c) () -> Void = {
        DispatchQueue.main.async { OverlayController.shared.clear() }
    }
    let hide: @convention(c) () -> Void = {
        DispatchQueue.main.async { OverlayController.shared.clear() }
    }
    let end: @convention(c) () -> Void = {
        DispatchQueue.main.async { OverlayController.shared.end() }
    }
    ss_configure_overlay(begin, stroke, clear, hide, end)
}
