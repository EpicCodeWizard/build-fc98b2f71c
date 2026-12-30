import UIKit

/// Samples one scroll view's contentOffset every display frame and rates each movement.
@MainActor
final class ScrollTracker {
    let name: String
    private weak var view: UIScrollView?
    private var last: CGPoint
    private var lastFrame = 0.0
    private var run: Run?
    private var total = 0.0

    private struct Run {
        var t0: Double
        var tMove: Double
        var from: CGPoint
        var deltas: [Double] = []
        var distance = 0.0
        var maxStep = 0.0
        var stalls = 0
        var stallFrames = 0
        var longestStall = 0.0
        var idle = 0
        var lateFrames = 0
    }

    init(_ name: String, _ view: UIScrollView) {
        self.name = name
        self.view = view
        last = view.contentOffset
    }

    /// Drops the current run (tab hidden or counters reset).
    func rebase() {
        run = nil
        total = 0
        last = view?.contentOffset ?? .zero
    }

    func tick(_ link: CADisplayLink) {
        guard let v = view else { return }
        let ft = link.timestamp
        let gap = lastFrame > 0 ? ft - lastFrame : 0
        lastFrame = ft
        let o = v.contentOffset
        let dx = Double(o.x - last.x), dy = Double(o.y - last.y)
        last = o
        let busy = v.isDragging || v.isDecelerating || v.isTracking
        let moved = dx != 0 || dy != 0

        // UIPageViewController jumps back by a page width when it re-centres; that isn't movement
        if v.isPagingEnabled, abs(dx) > Double(v.bounds.width) * 0.9 {
            Probe.shared.log("recentre", ft, ["view": name, "dx": dx, "ox": o.x])
            return
        }
        if run == nil {
            guard moved else { return }
            run = Run(t0: ft, tMove: ft, from: CGPoint(x: o.x - dx, y: o.y - dy))
        }
        guard var r = run else { return }

        if moved || r.idle < 3 {
            Probe.shared.log("scroll", ft, [
                "view": name, "ox": o.x, "oy": o.y, "dx": dx, "dy": dy,
                "drag": v.isDragging, "decel": v.isDecelerating, "track": v.isTracking,
            ])
        }
        if moved {
            if r.idle > 0 {
                // it stopped and went on: those still frames count as a stall
                r.stalls += 1
                r.stallFrames += r.idle
                r.longestStall = max(r.longestStall, ft - r.tMove)
                r.deltas.append(contentsOf: repeatElement(0, count: r.idle))
                r.idle = 0
            }
            let step = abs(dx) >= abs(dy) ? dx : dy
            r.deltas.append(step)
            r.distance += abs(step)
            r.maxStep = max(r.maxStep, abs(step))
            if r.deltas.count > 1, gap > link.duration * 1.5 { r.lateFrames += 1 }
            r.tMove = ft
        } else {
            r.idle += 1
        }
        run = r
        if !moved, !busy, ft - r.tMove > 0.15 { finish(r, o) }
    }

    private func finish(_ r: Run, _ o: CGPoint) {
        run = nil
        total += r.distance
        let accel = zip(r.deltas.dropFirst(), r.deltas).map { $0 - $1 }
        let ms = (r.tMove - r.t0) * 1000
        Probe.shared.log("scrollrun", r.tMove, [
            "view": name, "distance": r.distance, "netX": o.x - r.from.x, "netY": o.y - r.from.y,
            "ms": ms, "frames": r.deltas.count, "maxStep": r.maxStep, "jerk": sd(r.deltas),
            "accelSd": sd(accel), "stalls": r.stalls, "stallFrames": r.stallFrames,
            "longestStallMs": r.longestStall * 1000, "lateFrames": r.lateFrames,
        ])
        Probe.shared.noteScroll(name, [
            "distance": r.distance, "netX": o.x - r.from.x, "netY": o.y - r.from.y, "ms": ms,
            "frames": r.deltas.count, "maxStep": r.maxStep, "jerk": sd(r.deltas),
            "accelSd": sd(accel), "stalls": r.stalls, "stallFrames": r.stallFrames,
            "longestStallMs": r.longestStall * 1000, "lateFrames": r.lateFrames,
            "offsetX": o.x, "offsetY": o.y, "totalDistance": total, "t": r.tMove,
        ])
        Probe.shared.show(String(format: "%@ %.0f pt  max %.1f  jerk %.2f  stalls %d", name, r.distance, r.maxStep, sd(r.deltas), r.stalls))
    }

    private func sd(_ a: [Double]) -> Double {
        guard a.count > 1 else { return 0 }
        let m = a.reduce(0, +) / Double(a.count)
        return (a.reduce(0) { $0 + ($1 - m) * ($1 - m) } / Double(a.count)).squareRoot()
    }
}
