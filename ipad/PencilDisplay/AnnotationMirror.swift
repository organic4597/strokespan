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