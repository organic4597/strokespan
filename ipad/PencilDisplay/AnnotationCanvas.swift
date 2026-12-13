import PencilKit
import SwiftUI
import UIKit

struct AnnotationCanvas: UIViewControllerRepresentable {
    let frame: UIImage
    let onClose: () -> Void

    func makeUIViewController(context: Context) -> AnnotationController {
        AnnotationController(frame: frame, onClose: onClose)
    }

    func updateUIViewController(_ controller: AnnotationController, context: Context) {
        // Keep the original desktop snapshot even while the stream advances.
        controller.onClose = onClose
    }
}

final class AnnotationController: UIViewController {
    var onClose: () -> Void
    private let snapshot: UIImage
    private let page = UIView()
    private let canvas = PKCanvasView()
    private let picker = PKToolPicker()
    private let toolbar = UIToolbar()
    private let history = UndoManager()
    override var undoManager: UndoManager? { history }

    init(frame: UIImage, onClose: @escaping () -> Void) {
        snapshot = frame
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
        toolbar.items = [
            UIBarButtonItem(barButtonSystemItem: .close, target: self, action: #selector(closeCanvas)),
            .flexibleSpace(),
            UIBarButtonItem(barButtonSystemItem: .undo, target: self, action: #selector(undoInk)),
            clear, .flexibleSpace(), share
        ]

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
        page.addSubview(canvas)
        picker.overrideUserInterfaceStyle = .light
        picker.addObserver(canvas)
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
            self?.canvas.drawing = PKDrawing()
            self?.canvas.undoManager?.removeAllActions()
        }
    }

    @objc private func closeCanvas() {
        guard !canvas.drawing.strokes.isEmpty else { return onClose() }
        confirm("Discard annotations and return to the live desktop?", action: "Discard", handler: onClose)
    }

    private func confirm(_ title: String, action: String, handler: @escaping () -> Void) {
        let alert = UIAlertController(title: title, message: nil, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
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
