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

        let penStyle = PenSample.InkStyle(color: 0xFF0000, width: 0.01, opacity: 1, tool: .pen)
        let markerStyle = PenSample.InkStyle(color: 0x00FF00, width: 0.04, opacity: 0.45, tool: .marker)
        let liveFirst = WritingStroke(id: UUID(), style: penStyle, points: [
            AnnotationMirrorPoint(x: 0, y: 0, force: 1),
            AnnotationMirrorPoint(x: 100, y: 50, force: 1),
        ])
        let liveSecond = WritingStroke(id: UUID(), style: markerStyle, points: [
            AnnotationMirrorPoint(x: 20, y: 20, force: 1),
        ])
        var live = WritingMirror()
        let liveStart = live.update(strokes: [liveFirst], canvasWidth: 200, canvasHeight: 100)
        precondition(liveStart.map(\.phase) == [.down, .move])
        var firstStyle = penStyle
        firstStyle.stroke_id = 1
        precondition(liveStart.allSatisfy { $0.overlay == .stroke && $0.style == firstStyle })
        let extendedFirst = WritingStroke(id: liveFirst.id, style: penStyle, points: liveFirst.points + [
            AnnotationMirrorPoint(x: 200, y: 100, force: 1),
        ])
        let liveMove = live.update(strokes: [extendedFirst], canvasWidth: 200, canvasHeight: 100)
        precondition(liveMove.map(\.phase) == [.move] && liveMove[0].x == 1 && liveMove[0].y == 1)
        let liveAppend = live.update(strokes: [extendedFirst, liveSecond], canvasWidth: 200, canvasHeight: 100)
        precondition(liveAppend.map(\.phase) == [.up, .down])
        var secondStyle = markerStyle
        secondStyle.stroke_id = 2
        precondition(liveMove[0].style == firstStyle && liveAppend[0].style == firstStyle)
        precondition(liveAppend[1].style == secondStyle)
        let liveEnd = live.finish(canvasWidth: 200, canvasHeight: 100)
        precondition(liveEnd.map(\.phase) == [.up])
        precondition(liveEnd[0].style == secondStyle)

        let corrected = WritingStroke(id: liveSecond.id, style: markerStyle, points: [
            AnnotationMirrorPoint(x: 150, y: 50, force: 1),
        ])
        let replay = live.update(strokes: [extendedFirst, corrected], canvasWidth: 200, canvasHeight: 100)
        precondition(replay.first?.overlay == .clear && replay.last?.x == 0.75)
        precondition(live.update(strokes: [extendedFirst, corrected], canvasWidth: 200, canvasHeight: 100).isEmpty)

        let erased = live.update(strokes: [liveSecond], canvasWidth: 200, canvasHeight: 100)
        precondition(erased[0].overlay == .clear)
        precondition(erased.dropFirst().map(\.phase) == [.down, .up])
        precondition(replay.dropFirst().compactMap { $0.style?.stroke_id } == [3, 3, 3, 3, 4, 4])
        secondStyle.stroke_id = 5
        precondition(erased.dropFirst().allSatisfy { $0.style == secondStyle })
        let cleared = live.update(strokes: [], canvasWidth: 200, canvasHeight: 100)
        precondition(cleared.count == 1 && cleared[0].overlay == .clear)
        live.reset()

        print("Annotation checks passed")
    }
}