import Foundation
import QuartzCore

/// The event log and rolling summary. Call from the main thread only; encoding and file writes
/// happen on `queue`.
final class Probe {
    static let shared = Probe()
    typealias Fields = KeyValuePairs<String, Any>

    /// Kinds that are received input: they flip the corner square and update the readout.
    static let inputKinds: Set<String> = [
        "touch", "hover", "pan", "press", "rawevent", "pinch", "rotate", "drag",
        "gckey", "gcmove", "gcbutton", "gcscroll",
    ]

    private let queue = DispatchQueue(label: "probe.log", qos: .utility)
    private let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
    private var timer: DispatchSourceTimer?
    // on queue
    private var pending = Data()
    private var file: FileHandle?

    // on main
    private(set) var fileName = ""
    private(set) var seq = 0
    private(set) var counts: [String: Int] = [:]
    private(set) var lastLine = "waiting for input"
    private(set) var recentKeys: [[String: Any]] = []
    private var taps: [[String: Any]] = []
    private var scroll: [String: [String: Any]] = [:]
    private var state: [String: Any] = [:]
    private var mouseSum = (dx: 0.0, dy: 0.0, sx: 0.0, sy: 0.0)
    private var summaryDirty = true
    private var lastSummary = 0.0
    private(set) var square = false
    private var lastFlip = 0.0
    var onSquare: ((Bool) -> Void)?

    private init() {
        openNewFile(reason: "launch")
        let t = DispatchSource.makeTimerSource(queue: queue)
        t.schedule(deadline: .now() + 0.1, repeating: 0.1, leeway: .milliseconds(20))
        t.setEventHandler { [weak self] in self?.writePending() }
        t.resume()
        timer = t
    }

    func openNewFile(reason: String) {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: docs.path)) ?? []
        let used = names.compactMap { n -> Int? in
            guard n.hasPrefix("events-"), n.hasSuffix(".jsonl") else { return nil }
            return Int(n.dropFirst(7).dropLast(6))
        }
        let name = "events-\((used.max() ?? 0) + 1).jsonl"
        let url = docs.appendingPathComponent(name)
        // created now, so the next call numbers past it
        FileManager.default.createFile(atPath: url.path, contents: nil)
        fileName = name
        seq = 0
        counts = [:]
        recentKeys = []
        taps = []
        scroll = [:]
        mouseSum = (0, 0, 0, 0)
        lastLine = "new log \(name)"
        queue.async {
            self.writePending()
            try? self.file?.close()
            self.file = try? FileHandle(forWritingTo: url)
        }
        log("start", nil, [
            "format": 1, "reason": reason, "file": name,
            "wall": Date().timeIntervalSince1970,
        ])
    }

    /// Appends one line: seq, t (CACurrentMediaTime), ets (the event's own time, same clock), k.
    func log(_ kind: String, _ ets: Double?, _ fields: Fields, t: Double = CACurrentMediaTime()) {
        seq += 1
        counts[kind, default: 0] += 1
        summaryDirty = true
        let input = Self.inputKinds.contains(kind)
        if input, t - lastFlip >= 1.0 / 60 {
            // two events in one video frame would cancel out, so at most one flip per 1/60 s
            lastFlip = t
            square.toggle()
            onSquare?(square)
        }
        let n = seq
        let sq = square ? 1 : 0
        queue.async {
            var s = "{\"n\":\(n),\"t\":"
            JSON.write(t, &s)
            if let ets {
                s += ",\"ets\":"
                JSON.write(ets, &s)
            }
            s += ",\"k\":\"\(kind)\""
            if input { s += ",\"sq\":\(sq)" }
            for (k, v) in fields {
                s += ",\"\(k)\":"
                JSON.write(v, &s)
            }
            s += "}\n"
            self.pending.append(contentsOf: s.utf8)
        }
    }

    func show(_ s: String) { lastLine = s }

    func noteKey(_ e: [String: Any]) { push(&recentKeys, e) }
    func noteTap(_ e: [String: Any]) { push(&taps, e) }
    func noteScroll(_ view: String, _ e: [String: Any]) { scroll[view] = e; summaryDirty = true }
    func noteState(_ key: String, _ v: Any) { state[key] = v; summaryDirty = true }
    func noteMouse(dx: Double, dy: Double) { mouseSum.dx += dx; mouseSum.dy += dy }
    func noteWheel(dx: Double, dy: Double) { mouseSum.sx += dx; mouseSum.sy += dy }

    private func push(_ a: inout [[String: Any]], _ e: [String: Any]) {
        a.append(e)
        if a.count > 30 { a.removeFirst(a.count - 30) }
        summaryDirty = true
    }

    /// Rewrites latest.json at most four times a second while something changed.
    func saveSummary(force: Bool = false) {
        let t = CACurrentMediaTime()
        guard force || (summaryDirty && t - lastSummary > 0.25) else { return }
        summaryDirty = false
        lastSummary = t
        var d = state
        d["file"] = fileName
        d["t"] = t
        d["wall"] = Date().timeIntervalSince1970
        d["events"] = seq
        d["counts"] = counts
        d["last"] = lastLine
        d["keys"] = recentKeys
        d["taps"] = taps
        d["scroll"] = scroll
        d["gcMouseTotal"] = [
            "dx": mouseSum.dx, "dy": mouseSum.dy, "scrollX": mouseSum.sx, "scrollY": mouseSum.sy,
        ]
        let url = docs.appendingPathComponent("latest.json")
        queue.async {
            var s = ""
            JSON.write(d, &s)
            try? Data(s.utf8).write(to: url, options: .atomic)
        }
    }

    /// Everything on disk before iOS may suspend the app.
    func flushNow() {
        saveSummary(force: true)
        queue.sync { self.writePending() }
    }

    private func writePending() {
        guard !pending.isEmpty, let file else { return }
        try? file.write(contentsOf: pending)
        pending.removeAll(keepingCapacity: true)
    }
}

/// JSONSerialization throws an ObjC exception on NaN and prints 17-digit doubles; this doesn't.
enum JSON {
    static func write(_ v: Any, _ s: inout String) {
        switch v {
        case let x as String: string(x, &s)
        case let x as Bool: s += x ? "true" : "false"
        case let x as Int: s += "\(x)"
        case let x as UInt64: s += "\(x)"
        case let x as Double: number(x, &s)
        case let x as CGFloat: number(Double(x), &s)
        case let x as Float: number(Double(x), &s)
        case let x as [Any]:
            s += "["
            for (i, e) in x.enumerated() {
                if i > 0 { s += "," }
                write(e, &s)
            }
            s += "]"
        case let x as [String: Any]:
            s += "{"
            for (i, k) in x.keys.sorted().enumerated() {
                if i > 0 { s += "," }
                string(k, &s)
                s += ":"
                write(x[k]!, &s)
            }
            s += "}"
        default: string("\(v)", &s)
        }
    }

    private static func number(_ d: Double, _ s: inout String) {
        guard d.isFinite else { s += "null"; return }
        s += "\((d * 1e6).rounded() / 1e6)"
    }

    private static func string(_ x: String, _ s: inout String) {
        s += "\""
        for u in x.unicodeScalars {
            switch u {
            case "\"": s += "\\\""
            case "\\": s += "\\\\"
            case "\n": s += "\\n"
            case _ where u.value < 0x20 || u.value == 0x7F: s += String(format: "\\u%04x", u.value)
            default: s.unicodeScalars.append(u)
            }
        }
        s += "\""
    }
}

/// FNV-1a 64 over UTF-8, easy to repeat on the PC.
func fnv1a(_ s: String) -> String {
    var h: UInt64 = 0xcbf2_9ce4_8422_2325
    for b in s.utf8 { h = (h ^ UInt64(b)) &* 0x100_0000_01b3 }
    return String(format: "%016llx", h)
}
