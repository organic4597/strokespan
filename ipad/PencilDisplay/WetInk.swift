import Foundation

struct WetInkPoint: Equatable {
    var x: Double
    var y: Double
}

struct WetInkState {
    private(set) var actual: [WetInkPoint] = []
    private(set) var predicted: [WetInkPoint] = []
    private(set) var visible = false

    mutating func begin(at point: WetInkPoint) {
        actual = [point]
        predicted = []
        visible = true
    }

    mutating func appendActual(_ point: WetInkPoint) {
        actual.append(point)
    }

    mutating func setPredicted(_ points: [WetInkPoint]) {
        predicted = points
    }

    mutating func finish() {
        predicted = []
    }

    mutating func clear() {
        actual = []
        predicted = []
        visible = false
    }

    var renderedPoints: [WetInkPoint] {
        actual + predicted
    }
}