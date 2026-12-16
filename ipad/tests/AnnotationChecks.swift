import Foundation

@main
struct AnnotationChecks {
    static func main() {
        let first = AnnotationStroke(id: UUID(), points: [
            AnnotationMirrorPoint(x: 0, y: 0, force: 1),
            AnnotationMirrorPoint(x: 100, y: 50, force: 1),
            AnnotationMirrorPoint(x: 200, y: 100, force: 1),
        ])

        var mirror = AnnotationMirror()
        mirror.seed(strokes: [])
        let downMoves = mirror.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
        precondition(downMoves.map(\.phase) == [.down, .move, .move])
        precondition(downMoves[0].x == 0 && downMoves[0].y == 0)
        precondition(downMoves[1].x == 0.5 && downMoves[1].y == 0.5)
        precondition(downMoves[2].x == 1 && downMoves[2].y == 1)
        precondition(downMoves.allSatisfy { $0.pressure == 0.5 })
        precondition(downMoves.allSatisfy { $0.overlay == .stroke })
        let up = mirror.finish(canvasWidth: 200, canvasHeight: 100)
        precondition(up.map(\.phase) == [.up] && up[0].pressure == 0)
        precondition(up.allSatisfy { $0.overlay == .stroke })

        let wide = AnnotationStroke(id: UUID(), points: [
            AnnotationMirrorPoint(x: 800, y: 450, force: 1),
            AnnotationMirrorPoint(x: 1600, y: 900, force: 1),
        ])
        var wideMirror = AnnotationMirror()
        wideMirror.seed(strokes: [])
        let wideSamples = wideMirror.update(strokes: [wide], canvasWidth: 1600, canvasHeight: 900)
        precondition(wideSamples[0].x == 0.5 && wideSamples[0].y == 0.5)
        precondition(wideSamples[1].x == 1 && wideSamples[1].y == 1)

        var seeded = AnnotationMirror()
        seeded.seed(strokes: [first])
        precondition(seeded.update(strokes: [first], canvasWidth: 200, canvasHeight: 100).isEmpty)

        let second = AnnotationStroke(id: UUID(), points: [
            AnnotationMirrorPoint(x: 10, y: 10, force: 1),
            AnnotationMirrorPoint(x: 20, y: 20, force: 1),
        ])
        var multi = AnnotationMirror()
        multi.seed(strokes: [])
        _ = multi.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
        let transition = multi.update(strokes: [first, second], canvasWidth: 200, canvasHeight: 100)
        precondition(transition.map(\.phase) == [.up, .down, .move])

        var undo = AnnotationMirror()
        undo.seed(strokes: [])
        _ = undo.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
        _ = undo.finish(canvasWidth: 200, canvasHeight: 100)
        precondition(undo.update(strokes: [], canvasWidth: 200, canvasHeight: 100).isEmpty)
        let third = AnnotationStroke(id: UUID(), points: [
            AnnotationMirrorPoint(x: 5, y: 5, force: 1),
        ])
        let afterUndo = undo.update(strokes: [third], canvasWidth: 200, canvasHeight: 100)
        precondition(afterUndo.map(\.phase) == [.down])

        var redo = AnnotationMirror()
        redo.seed(strokes: [])
        _ = redo.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
        _ = redo.update(strokes: [], canvasWidth: 200, canvasHeight: 100)
        precondition(redo.update(strokes: [first], canvasWidth: 200, canvasHeight: 100).isEmpty)
        precondition(redo.update(strokes: [first], canvasWidth: 200, canvasHeight: 100).isEmpty)

        var removed = AnnotationMirror()
        removed.seed(strokes: [])
        _ = removed.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
        _ = removed.update(strokes: [], canvasWidth: 200, canvasHeight: 100)
        _ = removed.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
        precondition(removed.update(strokes: [first], canvasWidth: 200, canvasHeight: 100).isEmpty)

        let edge = AnnotationStroke(id: UUID(), points: [
            AnnotationMirrorPoint(x: -10, y: 120, force: 10),
        ])
        var clamped = AnnotationMirror()
        clamped.seed(strokes: [])
        let edgeSamples = clamped.update(strokes: [edge], canvasWidth: 200, canvasHeight: 100)
        precondition(edgeSamples[0].x == 0 && edgeSamples[0].y == 1)
        precondition(edgeSamples[0].pressure == 1)

        print("Annotation checks passed")
    }
}