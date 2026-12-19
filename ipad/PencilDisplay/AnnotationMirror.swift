import Foundation

struct WritingStrokeIdentity: Hashable {
    let creationDate: Date
    let randomSeed: UInt32
}

/// Reuses converted strokes that did not change. The last strokes are always
/// refreshed because PencilKit can still refine an active or just-ended stroke.
struct StrokeSnapshotCache<Value> {
    private struct Entry {
        let signature: Int
        let value: Value
    }

    private var entries: [WritingStrokeIdentity: Entry] = [:]

    mutating func removeAll() {
        entries.removeAll(keepingCapacity: true)
    }

    mutating func values(
        keys: [(id: WritingStrokeIdentity, signature: Int)],
        refreshLast: Int = 2,
        convert: (Int) -> Value
    ) -> [Value] {
        var next = [WritingStrokeIdentity: Entry](minimumCapacity: keys.count)
        var result: [Value] = []
        result.reserveCapacity(keys.count)
        let fixedEnd = max(0, keys.count - max(0, refreshLast))
        for (index, key) in keys.enumerated() {
            if index < fixedEnd, let entry = entries[key.id], entry.signature == key.signature {
                next[key.id] = entry
                result.append(entry.value)
            } else {
                let value = convert(index)
                next[key.id] = Entry(signature: key.signature, value: value)
                result.append(value)
            }
        }
        entries = next
        return result
    }
}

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

enum WritingUpdate {
    case samples([PenSample])
    case snapshot(OverlaySnapshot)
}

/// Mirrors a live PencilKit canvas to the PC overlay. Appends stream
/// incrementally; erasing, lasso moves, undo, and other edits rebuild the
/// overlay with a clear followed by every remaining stroke.
struct WritingMirror {
    private var known: [WritingStroke] = []
    private var strokeNumber: UInt64 = 0

    private mutating func beginStyle(_ ink: PenSample.InkStyle?) -> PenSample.InkStyle? {
        strokeNumber += 1
        var style = ink
        style?.stroke_id = strokeNumber
        return style
    }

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
    ) -> WritingUpdate {
        if known.isEmpty && strokes.isEmpty { return .samples([]) }
        guard canAppend(strokes) else {
            return .snapshot(rebuild(strokes: strokes, canvasWidth: canvasWidth, canvasHeight: canvasHeight))
        }
        var output: [PenSample] = []
        let oldCount = known.count
        if oldCount > 0 {
            let index = oldCount - 1
            let stroke = strokes[index]
            if stroke.points.count > known[index].points.count {
                let style = openStyle ?? stroke.style
                for point in stroke.points[known[index].points.count...] {
                    output.append(sample(point, .move, canvasWidth, canvasHeight, style: style))
                    lastPoint = point
                }
                known[index] = stroke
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
                let style = beginStyle(stroke.style)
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
                known.append(stroke)
            }
        }
        return .samples(output)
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
    ) -> OverlaySnapshot {
        let width = max(canvasWidth, 1)
        let height = max(canvasHeight, 1)
        var snapshotStrokes: [OverlaySnapshot.Stroke] = []
        snapshotStrokes.reserveCapacity(strokes.count)
        for stroke in strokes {
            guard !stroke.points.isEmpty else { continue }
            let style = beginStyle(stroke.style)
            func quantize(_ value: Double) -> UInt16 {
                UInt16((min(1, max(0, value)) * 65535).rounded())
            }
            var points: [UInt16] = []
            points.reserveCapacity(stroke.points.count * 3)
            for point in stroke.points {
                points.append(quantize(point.x / width))
                points.append(quantize(point.y / height))
                points.append(quantize(point.force / 2))
            }
            snapshotStrokes.append(OverlaySnapshot.Stroke(style: style, points: points))
        }
        let snapshot = OverlaySnapshot(strokes: snapshotStrokes)
        known = strokes
        open = false
        activeID = nil
        openStyle = nil
        lastPoint = nil
        return snapshot
    }

    private func canAppend(_ strokes: [WritingStroke]) -> Bool {
        guard strokes.count >= known.count else { return false }
        let stable = max(0, known.count - 2)
        for index in 0..<stable {
            let previous = known[index]
            let stroke = strokes[index]
            guard stroke.id == previous.id, stroke.style == previous.style,
                  stroke.points.count == previous.points.count else { return false }
        }
        for index in stable..<known.count {
            let previous = known[index]
            let stroke = strokes[index]
            // PencilKit can correct points after the tool ends; only nearby strokes are rechecked.
            guard stroke.id == previous.id, stroke.style == previous.style,
                  stroke.points.starts(with: previous.points) else { return false }
            if stroke.points.count > previous.points.count {
                guard index == strokes.count - 1, open, activeID == stroke.id else { return false }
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