import Foundation

@main
struct WetInkChecks {
    static func main() {
        var state = WetInkState()
        precondition(!state.visible && state.renderedPoints.isEmpty)

        state.begin(at: WetInkPoint(x: 1, y: 2))
        precondition(state.visible)
        precondition(state.actual == [WetInkPoint(x: 1, y: 2)])
        precondition(state.renderedPoints == [WetInkPoint(x: 1, y: 2)])

        state.setPredicted([WetInkPoint(x: 3, y: 4)])
        state.appendActual(WetInkPoint(x: 2, y: 3))
        precondition(state.actual == [WetInkPoint(x: 1, y: 2), WetInkPoint(x: 2, y: 3)])
        precondition(state.renderedPoints == [
            WetInkPoint(x: 1, y: 2),
            WetInkPoint(x: 2, y: 3),
            WetInkPoint(x: 3, y: 4),
        ])

        state.finish()
        precondition(state.visible)
        precondition(state.predicted.isEmpty)
        precondition(state.renderedPoints == state.actual)

        state.clear()
        precondition(!state.visible)
        precondition(state.actual.isEmpty && state.predicted.isEmpty)
        precondition(state.renderedPoints.isEmpty)

        state.begin(at: WetInkPoint(x: 9, y: 9))
        state.begin(at: WetInkPoint(x: 5, y: 5))
        precondition(state.actual == [WetInkPoint(x: 5, y: 5)])

        print("WetInk checks passed")
    }
}