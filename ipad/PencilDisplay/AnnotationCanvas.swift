import PencilKit
import SwiftUI
import UIKit

struct AnnotationCanvas: UIViewControllerRepresentable {
    let frame: UIImage
    let send: (PenSample) -> Void
    @Binding var mirrorToPC: Bool
    let onClose: () -> Void

    func makeUIViewController(context: Context) -> AnnotationController {
        AnnotationController(
            frame: frame,
            send: send,
            mirrorToPC: $mirrorToPC,
            onClose: onClose
        )
    }

    func updateUIViewController(_ controller: AnnotationController, context: Context) {
        // Keep the original desktop snapshot even while the stream advances.
        controller.send = send
        controller.updateMirror($mirrorToPC, current: mirrorToPC)
        controller.onClose = onClose
    }
}

final class AnnotationController: UIViewController {
    var send: (PenSample) -> Void
    var onClose: () -> Void
    private var mirrorBinding: Binding<Bool>
    private var mirrorEnabled: Bool
    private let snapshot: UIImage
    private let page = UIView()
    private let canvas = PKCanvasView()
    private let picker = PKToolPicker()
    private let toolbar = UIToolbar()
    private let mirrorStatus = UILabel()
    private let history = UndoManager()
    private var mirror = AnnotationMirror()
    private var mirroringStroke = false
    private var strokeIDs: [WritingStrokeIdentity: UUID] = [:]
    private var strokeCache = StrokeSnapshotCache<AnnotationStroke>()
    private var mirrorButton: UIBarButtonItem?
    override var undoManager: UndoManager? { history }

    init(
        frame: UIImage,
        send: @escaping (PenSample) -> Void,
        mirrorToPC: Binding<Bool>,
        onClose: @escaping () -> Void
    ) {
        snapshot = frame
        self.send = send
        mirrorBinding = mirrorToPC
        mirrorEnabled = mirrorToPC.wrappedValue
        self.onClose = onClose
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        view.addSubview(page)
        view.addSubview(toolbar)
        let clear = UIBarButtonItem(barButtonSystemItem: .trash, target: self, action: #selector(clearInk))
        clear.accessibilityLabel = "Clear annotations"
        let share = UIBarButtonItem(barButtonSystemItem: .action, target: self, action: #selector(sharePNG(_:)))
        share.accessibilityLabel = "Share annotated PNG"
        let mirrorButton = UIBarButtonItem(
            title: "PC 미러링: 꺼짐",
            style: .plain,
            target: self,
            action: #selector(toggleMirror)
        )
        mirrorButton.accessibilityLabel = "Mirror annotations to PC"
        self.mirrorButton = mirrorButton
        toolbar.items = [
            UIBarButtonItem(barButtonSystemItem: .close, target: self, action: #selector(closeCanvas)),
            .flexibleSpace(),
            UIBarButtonItem(barButtonSystemItem: .undo, target: self, action: #selector(undoInk)),
            clear,
            mirrorButton,
            .flexibleSpace(),
            share
        ]

        mirrorStatus.font = .preferredFont(forTextStyle: .footnote)
        mirrorStatus.textColor = .secondaryLabel
        mirrorStatus.textAlignment = .center
        mirrorStatus.numberOfLines = 2
        mirrorStatus.isHidden = true
        view.addSubview(mirrorStatus)

        // A fixed page keeps strokes, lasso selections and undo in the same coordinates on resize.
        page.bounds = CGRect(origin: .zero, size: snapshot.size)
        page.clipsToBounds = true
        let desktop = UIImageView(image: snapshot)
        desktop.frame = page.bounds
        page.addSubview(desktop)
        canvas.frame = page.bounds
        canvas.contentSize = page.bounds.size
        canvas.contentInsetAdjustmentBehavior = .never
        canvas.isScrollEnabled = false
        canvas.isOpaque = false
        canvas.backgroundColor = .clear
        canvas.overrideUserInterfaceStyle = .light
        canvas.drawingPolicy = .anyInput
        canvas.accessibilityLabel = "Annotate desktop snapshot"
        canvas.delegate = self
        page.addSubview(canvas)
        picker.overrideUserInterfaceStyle = .light
        picker.addObserver(canvas)
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(restoreCanvasFocus),
            name: UIApplication.didBecomeActiveNotification,
            object: nil
        )
        if mirrorEnabled {
            send(PenSample.command(.clear))
            mirror.seed(strokes: currentStrokes())
        }
        updateMirrorUI()
    }

    deinit {
        NotificationCenter.default.removeObserver(self)
    }

    @objc private func restoreCanvasFocus() {
        guard isViewLoaded, view.window != nil, presentedViewController == nil else { return }
        picker.setVisible(true, forFirstResponder: canvas)
        canvas.becomeFirstResponder()
    }

    private func restoreCanvasFocusSoon() {
        DispatchQueue.main.async { [weak self] in
            self?.restoreCanvasFocus()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let safe = view.safeAreaLayoutGuide.layoutFrame
        let (bar, area) = safe.divided(atDistance: 52, from: .minYEdge)
        toolbar.frame = bar
        guard area.width > 0, area.height > 0, !page.bounds.isEmpty else { return }
        let scale = min(area.width / page.bounds.width, area.height / page.bounds.height)
        page.transform = CGAffineTransform(scaleX: scale, y: scale)
        page.center = CGPoint(x: area.midX, y: area.midY)
        mirrorStatus.frame = CGRect(
            x: safe.minX + 16,
            y: safe.maxY - 44,
            width: safe.width - 32,
            height: 40
        )
        assert(canvas.bounds.size == page.bounds.size)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        picker.setVisible(true, forFirstResponder: canvas)
        canvas.becomeFirstResponder()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        picker.setVisible(false, forFirstResponder: canvas)
        canvas.resignFirstResponder()
    }

    @objc private func undoInk() {
        canvas.undoManager?.undo()
    }

    @objc private func clearInk() {
        guard !canvas.drawing.strokes.isEmpty else { return }
        confirm("Clear all annotations?", action: "Clear") { [weak self] in
            guard let self else { return }
            self.canvas.drawing = PKDrawing()
            self.canvas.undoManager?.removeAllActions()
            if self.mirrorEnabled {
                self.mirror.seed(strokes: self.currentStrokes())
                self.send(PenSample.command(.clear))
            }
            self.restoreCanvasFocusSoon()
        }
    }

    @objc private func closeCanvas() {
        guard !canvas.drawing.strokes.isEmpty else { return leaveCanvas() }
        confirm("Discard annotations and return to the live desktop?", action: "Discard") { [weak self] in
            self?.leaveCanvas()
        }
    }

    private func leaveCanvas() {
        flushMirror()
        if mirrorEnabled {
            send(PenSample.command(.hide))
        }
        onClose()
    }

    @objc private func toggleMirror() {
        if mirrorEnabled {
            setMirror(false)
            return
        }
        let alert = UIAlertController(
            title: "PC 미러링",
            message: "선택한 PC 모니터 전체에 투명 오버레이로 주석을 표시합니다. 다른 앱 위에 겹쳐 보이며 마우스·펜 입력에는 영향을 주지 않습니다.",
            preferredStyle: .alert
        )
        alert.addAction(UIAlertAction(title: "취소", style: .cancel) { [weak self] _ in
            self?.restoreCanvasFocusSoon()
        })
        alert.addAction(UIAlertAction(title: "켜기", style: .default) { [weak self] _ in
            self?.setMirror(true)
            self?.restoreCanvasFocusSoon()
        })
        present(alert, animated: true)
    }

    func updateMirror(_ binding: Binding<Bool>, current: Bool) {
        mirrorBinding = binding
        syncMirror(current)
    }

    private func syncMirror(_ current: Bool) {
        guard current != mirrorEnabled else { return }
        mirrorEnabled = current
        if mirrorEnabled {
            send(PenSample.command(.clear))
            mirror.seed(strokes: currentStrokes())
        } else {
            flushMirror()
            send(PenSample.command(.clear))
            mirror.reset()
        }
        updateMirrorUI()
    }

    private func setMirror(_ enabled: Bool) {
        mirrorBinding.wrappedValue = enabled
        syncMirror(enabled)
    }

    private func updateMirrorUI() {
        mirrorButton?.title = mirrorEnabled ? "PC 미러링: 켜짐" : "PC 미러링: 꺼짐"
        mirrorStatus.text = "PC 미러링 중 · 선택 모니터에 투명 오버레이로 표시 · 실행 취소/지우개는 iPad에만 적용"
        mirrorStatus.isHidden = !mirrorEnabled
    }

    private func currentStrokes() -> [AnnotationStroke] {
        let raw = canvas.drawing.strokes
        let keys = raw.map { stroke in
            (
                id: WritingStrokeIdentity(
                    creationDate: stroke.path.creationDate,
                    randomSeed: stroke.randomSeed
                ),
                signature: stroke.path.count
            )
        }
        return strokeCache.values(keys: keys) { index in
            let stroke = raw[index]
            let points = stroke.path.interpolatedPoints(by: .distance(2)).map { point in
                let location = point.location.applying(stroke.transform)
                return AnnotationMirrorPoint(
                    x: Double(location.x),
                    y: Double(location.y),
                    force: Double(point.force)
                )
            }
            return AnnotationStroke(id: strokeID(stroke), points: points)
        }
    }

    private func strokeID(_ stroke: PKStroke) -> UUID {
        let key = WritingStrokeIdentity(
            creationDate: stroke.path.creationDate,
            randomSeed: stroke.randomSeed
        )
        if let id = strokeIDs[key] { return id }
        let id = UUID()
        strokeIDs[key] = id
        return id
    }

    private func flushMirror() {
        let samples = mirror.finish(
            canvasWidth: Double(canvas.bounds.width),
            canvasHeight: Double(canvas.bounds.height)
        )
        for sample in samples {
            send(sample)
        }
    }

    private func confirm(_ title: String, action: String, handler: @escaping () -> Void) {
        let alert = UIAlertController(title: title, message: nil, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { [weak self] _ in
            self?.restoreCanvasFocusSoon()
        })
        alert.addAction(UIAlertAction(title: action, style: .destructive) { _ in handler() })
        present(alert, animated: true)
    }

    @objc private func sharePNG(_ sender: UIBarButtonItem) {
        let rect = page.bounds
        guard !rect.isEmpty else { return }
        let format = UIGraphicsImageRendererFormat()
        format.scale = snapshot.scale
        let renderer = UIGraphicsImageRenderer(size: rect.size, format: format)
        let data = renderer.pngData { _ in
            snapshot.draw(in: rect)
            canvas.traitCollection.performAsCurrent {
                canvas.drawing.image(from: rect, scale: snapshot.scale).draw(in: rect)
            }
        }
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("Annotation-\(UUID()).png")
        do {
            try data.write(to: url, options: .atomic)
        } catch {
            let alert = UIAlertController(title: "Couldn’t export PNG", message: error.localizedDescription, preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: "OK", style: .default))
            present(alert, animated: true)
            return
        }
        let sheet = UIActivityViewController(activityItems: [url], applicationActivities: nil)
        sheet.popoverPresentationController?.barButtonItem = sender
        sheet.completionWithItemsHandler = { _, _, _, _ in
            try? FileManager.default.removeItem(at: url)
        }
        present(sheet, animated: true)
    }
}

extension AnnotationController: PKCanvasViewDelegate {
    func canvasViewDidBeginUsingTool(_ canvasView: PKCanvasView) {
        mirroringStroke = canvasView.tool is PKInkingTool
        if !mirroringStroke { strokeCache.removeAll() }
        guard mirrorEnabled else { return }
        flushMirror()
        if !mirroringStroke {
            mirror.seed(strokes: currentStrokes())
        }
    }

    func canvasViewDrawingDidChange(_ canvasView: PKCanvasView) {
        guard mirrorEnabled else { return }
        guard mirroringStroke else {
            strokeCache.removeAll()
            mirror.seed(strokes: currentStrokes())
            return
        }
        let samples = mirror.update(
            strokes: currentStrokes(),
            canvasWidth: Double(canvasView.bounds.width),
            canvasHeight: Double(canvasView.bounds.height)
        )
        for sample in samples {
            send(sample)
        }
    }

    func canvasViewDidEndUsingTool(_ canvasView: PKCanvasView) {
        let wasMirroring = mirroringStroke
        mirroringStroke = false
        guard mirrorEnabled else { return }
        guard wasMirroring else {
            mirror.seed(strokes: currentStrokes())
            return
        }
        let samples = mirror.update(
            strokes: currentStrokes(),
            canvasWidth: Double(canvasView.bounds.width),
            canvasHeight: Double(canvasView.bounds.height)
        )
        for sample in samples {
            send(sample)
        }
        flushMirror()
    }
}
