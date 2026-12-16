import Foundation

struct AnnotationMirrorPoint: Equatable {
    var x: Double
    var y: Double
    var force: Double
}

struct AnnotationStroke: Equatable {
    let id: UUID
    let points: [AnnotationMirrorPoint]
}

struct AnnotationMirror {
    private var knownIDs: [UUID] = []
    private var seenIDs = Set<UUID>()
    private var finishedIDs = Set<UUID>()
    private var activeID: UUID?
    private var pointCount = 0
    private var active = false
    private var lastPoint: AnnotationMirrorPoint?

    mutating func seed(strokes: [AnnotationStroke]) {
        knownIDs = strokes.map(\.id)
        seenIDs = Set(knownIDs)
        finishedIDs = Set(knownIDs)
        resetActive()
    }

    mutating func reset() {
        knownIDs = []
        seenIDs = []
        finishedIDs = []
        resetActive()
    }

    mutating func update(
        strokes: [AnnotationStroke],
        canvasWidth: Double,
        canvasHeight: Double
    ) -> [PenSample] {
        var output: [PenSample] = []
        let ids = strokes.map(\.id)

        if ids != knownIDs {
            if ids.count == knownIDs.count + 1,
               ids.dropLast() == knownIDs[...],
               let newID = ids.last {
                finalizeActive(&output, canvasWidth, canvasHeight)
                knownIDs = ids
                guard !seenIDs.contains(newID) else {
                    return output
                }
                seenIDs.insert(newID)
            } else {
                finalizeActive(&output, canvasWidth, canvasHeight)
                knownIDs = ids
                return output
            }
        }

        guard let stroke = strokes.last else { return output }
        if activeID == nil, finishedIDs.contains(stroke.id) {
            return output
        }
        if activeID != stroke.id {
            activeID = stroke.id
            pointCount = 0
            active = false
            lastPoint = nil
        }
        if pointCount == 0, let first = stroke.points.first {
            output.append(sample(first, .down, canvasWidth, canvasHeight))
            active = true
            pointCount = 1
            lastPoint = first
        }
        while pointCount < stroke.points.count {
            let point = stroke.points[pointCount]
            output.append(sample(point, .move, canvasWidth, canvasHeight))
            pointCount += 1
            lastPoint = point
        }
        return output
    }

    mutating func finish(canvasWidth: Double, canvasHeight: Double) -> [PenSample] {
        var output: [PenSample] = []
        finalizeActive(&output, canvasWidth, canvasHeight)
        return output
    }

    private mutating func finalizeActive(
        _ output: inout [PenSample],
        _ canvasWidth: Double,
        _ canvasHeight: Double
    ) {
        if active, let lastPoint {
            output.append(sample(lastPoint, .up, canvasWidth, canvasHeight))
        }
        if let activeID {
            finishedIDs.insert(activeID)
        }
        resetActive()
    }

    private mutating func resetActive() {
        activeID = nil
        pointCount = 0
        active = false
        lastPoint = nil
    }

    private func sample(
        _ point: AnnotationMirrorPoint,
        _ phase: PenSample.Phase,
        _ canvasWidth: Double,
        _ canvasHeight: Double
    ) -> PenSample {
        let width = max(canvasWidth, 1)
        let height = max(canvasHeight, 1)
        let x = min(1, max(0, point.x / width))
        let y = min(1, max(0, point.y / height))
        let pressure = phase == .up ? 0 : min(1, max(0, point.force / 2))
        return PenSample(
            phase: phase,
            x: x,
            y: y,
            pressure: pressure,
            tilt_x: 0,
            tilt_y: 0,
            overlay: .stroke
        )
    }
}

struct WritingStroke: Equatable {
    let id: UUID
    let style: PenSample.InkStyle?
    let points: [AnnotationMirrorPoint]
}

/// Mirrors a live PencilKit canvas to the PC overlay. Appends stream
/// incrementally; erasing, lasso moves, undo, and other edits rebuild the
/// overlay with a clear followed by every remaining stroke.
struct WritingMirror {
    private struct Known {
        var id: UUID
        var count: Int
    }

    private var known: [Known] = []
    private var open = false
    private var activeID: UUID?
    private var openStyle: PenSample.InkStyle?
    private var lastPoint: AnnotationMirrorPoint?

    mutating func reset() {
        known = []
        open = false
        activeID = nil
        openStyle = nil
        lastPoint = nil
    }

    mutating func update(
        strokes: [WritingStroke],
        canvasWidth: Double,
        canvasHeight: Double
    ) -> [PenSample] {
        if known.isEmpty && strokes.isEmpty { return [] }
        guard canAppend(strokes) else {
            return rebuild(strokes: strokes, canvasWidth: canvasWidth, canvasHeight: canvasHeight)
        }
        var output: [PenSample] = []
        let oldCount = known.count
        if oldCount > 0 {
            let index = oldCount - 1
            let stroke = strokes[index]
            if stroke.points.count > known[index].count {
                let style = openStyle ?? stroke.style
                for point in stroke.points[known[index].count...] {
                    output.append(sample(point, .move, canvasWidth, canvasHeight, style: style))
                    lastPoint = point
                }
                known[index].count = stroke.points.count
            }
        }
        if strokes.count > oldCount {
            if open, let lastPoint {
                output.append(sample(lastPoint, .up, canvasWidth, canvasHeight, style: openStyle))
                open = false
                activeID = nil
            }
            for index in oldCount..<strokes.count {
                let stroke = strokes[index]
                if open, let lastPoint {
                    output.append(sample(lastPoint, .up, canvasWidth, canvasHeight, style: openStyle))
                    open = false
                }
                let style = stroke.style
                if let first = stroke.points.first {
                    output.append(sample(first, .down, canvasWidth, canvasHeight, style: style))
                    activeID = stroke.id
                    openStyle = style
                    open = true
                    lastPoint = first
                    for point in stroke.points.dropFirst() {
                        output.append(sample(point, .move, canvasWidth, canvasHeight, style: style))
                        lastPoint = point
                    }
                } else {
                    activeID = stroke.id
                    openStyle = style
                    open = false
                    lastPoint = nil
                }
                known.append(Known(id: stroke.id, count: stroke.points.count))
            }
        }
        return output
    }

    mutating func finish(canvasWidth: Double, canvasHeight: Double) -> [PenSample] {
        var output: [PenSample] = []
        if open, let lastPoint {
            output.append(sample(lastPoint, .up, canvasWidth, canvasHeight, style: openStyle))
        }
        open = false
        activeID = nil
        openStyle = nil
        lastPoint = nil
        return output
    }

    mutating func rebuild(
        strokes: [WritingStroke],
        canvasWidth: Double,
        canvasHeight: Double
    ) -> [PenSample] {
        var output: [PenSample] = [PenSample.command(.clear)]
        for stroke in strokes {
            guard let first = stroke.points.first else { continue }
            output.append(sample(first, .down, canvasWidth, canvasHeight, style: stroke.style))
            for point in stroke.points.dropFirst() {
                output.append(sample(point, .move, canvasWidth, canvasHeight, style: stroke.style))
            }
            if let last = stroke.points.last {
                output.append(sample(last, .up, canvasWidth, canvasHeight, style: stroke.style))
            }
        }
        known = strokes.map { Known(id: $0.id, count: $0.points.count) }
        open = false
        activeID = nil
        openStyle = nil
        lastPoint = nil
        return output
    }

    private func canAppend(_ strokes: [WritingStroke]) -> Bool {
        guard strokes.count >= known.count else { return false }
        for index in 0..<known.count {
            guard strokes[index].id == known[index].id else { return false }
            let count = strokes[index].points.count
            if index < known.count - 1 {
                guard count == known[index].count else { return false }
            } else {
                guard count >= known[index].count else { return false }
                if count > known[index].count {
                    guard strokes.count == known.count, open, activeID == strokes[index].id else {
                        return false
                    }
                } else if strokes.count > known.count {
                    guard count == known[index].count else { return false }
                }
            }
        }
        return true
    }

    private func sample(
        _ point: AnnotationMirrorPoint,
        _ phase: PenSample.Phase,
        _ canvasWidth: Double,
        _ canvasHeight: Double,
        style: PenSample.InkStyle?
    ) -> PenSample {
        let width = max(canvasWidth, 1)
        let height = max(canvasHeight, 1)
        let x = min(1, max(0, point.x / width))
        let y = min(1, max(0, point.y / height))
        let pressure = phase == .up ? 0 : min(1, max(0, point.force / 2))
        return PenSample(
            phase: phase,
            x: x,
            y: y,
            pressure: pressure,
            tilt_x: 0,
            tilt_y: 0,
            overlay: .stroke,
            style: style
        )
    }
}