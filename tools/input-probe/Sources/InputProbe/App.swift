import GameController
import UIKit

@main
enum Main {
    static func main() {
        UIApplicationMain(
            CommandLine.argc, CommandLine.unsafeArgv,
            NSStringFromClass(ProbeApplication.self), NSStringFromClass(AppDelegate.self))
    }
}

/// Sees every UIEvent once, before any view or recogniser does.
@objc(ProbeApplication)
final class ProbeApplication: UIApplication {
    override func sendEvent(_ event: UIEvent) {
        InputTap.shared.saw(event)
        super.sendEvent(event)
    }
}

@objc(AppDelegate)
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ app: UIApplication, didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]?
    ) -> Bool {
        app.isIdleTimerDisabled = true
        let names: [(Notification.Name, String)] = [
            (UIApplication.willResignActiveNotification, "resign"),
            (UIApplication.didBecomeActiveNotification, "active"),
            (UIApplication.didEnterBackgroundNotification, "background"),
            (UIApplication.willEnterForegroundNotification, "foreground"),
        ]
        for (n, label) in names {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: nil) { _ in
                Probe.shared.log("app", nil, ["state": label])
                Probe.shared.noteState("app", label)
                if label != "active" { Probe.shared.flushNow() }
            }
        }
        RawHID.shared.start()
        return true
    }

    func application(
        _: UIApplication, configurationForConnecting session: UISceneSession,
        options _: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let c = UISceneConfiguration(name: nil, sessionRole: session.role)
        Probe.shared.log("scene", nil, ["role": session.role.rawValue, "captured": UIScreen.main.isCaptured, "screens": UIScreen.screens.count])
        // USB screen capture shows up as an external display: without a window there, iOS mirrors the phone
        if session.role == .windowApplication { c.delegateClass = SceneDelegate.self }
        return c
    }
}

@objc(SceneDelegate)
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo _: UISceneSession, options _: UIScene.ConnectionOptions) {
        guard let ws = scene as? UIWindowScene else { return }
        let w = UIWindow(windowScene: ws)
        w.rootViewController = RootVC()
        w.makeKeyAndVisible()
        window = w
    }
}

/// Logs touches, presses and the raw scroll/transform events that pass through the application.
@MainActor
final class InputTap {
    static let shared = InputTap()
    private var ids: [ObjectIdentifier: Int] = [:]
    private var nextID = 1
    private var seenPresses: [String] = []
    /// Timestamp of the last touch, hover, scroll or transform event; recognisers have none of their own.
    private(set) var lastEvent = 0.0
    var onTouch: ((CGPoint, UITouch.Phase) -> Void)?
    var onKeyDown: ((UIKey) -> Void)?

    func saw(_ e: UIEvent) {
        let t = CACurrentMediaTime()
        if let p = e as? UIPressesEvent {
            for press in p.allPresses { saw(press, via: "app", t: t) }
            return
        }
        lastEvent = e.timestamp
        switch e.type {
        case .touches:
            for touch in e.allTouches ?? [] where touch.phase != .stationary { saw(touch, e, t) }
        case .scroll, .transform:
            // no public payload: the pan and pinch recognisers carry the amounts
            Probe.shared.log("rawevent", e.timestamp, [
                "type": e.type == .scroll ? "scroll" : "transform",
                "mods": e.modifierFlags.rawValue, "buttons": e.buttonMask.rawValue,
            ], t: t)
        default: break
        }
    }

    private func saw(_ touch: UITouch, _ e: UIEvent, _ t: Double) {
        let key = ObjectIdentifier(touch)
        if touch.phase == .began || ids[key] == nil {
            ids[key] = nextID
            nextID += 1
        }
        let id = ids[key]!
        let p = touch.preciseLocation(in: nil)
        let phase = phaseName(touch.phase)
        let type = typeName(touch.type)
        // every hardware sample iOS merged into this delivery, oldest first
        let merged = (e.coalescedTouches(for: touch) ?? []).map { c -> [Any] in
            let q = c.preciseLocation(in: nil)
            return [c.timestamp, q.x, q.y]
        }
        Probe.shared.log("touch", touch.timestamp, [
            "id": id, "phase": phase, "x": p.x, "y": p.y, "type": type,
            "buttons": e.buttonMask.rawValue, "mods": e.modifierFlags.rawValue,
            "taps": touch.tapCount, "radius": touch.majorRadius, "force": touch.force,
            "view": touch.view.map { String(describing: Swift.type(of: $0)) } ?? "",
            "merged": merged.count > 1 ? merged : [],
        ], t: t)
        Probe.shared.show(String(format: "%@ %@ %.1f, %.1f", type, phase, p.x, p.y))
        if touch.phase == .began || touch.phase == .ended || touch.phase == .cancelled {
            Probe.shared.noteTap([
                "t": t, "ets": touch.timestamp, "id": id, "phase": phase, "x": p.x, "y": p.y,
                "type": type, "buttons": e.buttonMask.rawValue,
            ])
        }
        onTouch?(p, touch.phase)
        if touch.phase == .ended || touch.phase == .cancelled { ids[key] = nil }
    }

    /// The same press can arrive through the application and the responder chain: first one wins.
    func saw(_ press: UIPress, via: String, t: Double = CACurrentMediaTime()) {
        guard press.phase != .stationary else { return }
        let code = press.key.map { Int($0.keyCode.rawValue) } ?? -1
        let phase: String
        switch press.phase {
        case .began: phase = "down"
        case .ended: phase = "up"
        case .cancelled: phase = "cancelled"
        default: phase = "changed"
        }
        let mark = "\(press.timestamp)|\(code)|\(press.type.rawValue)|\(phase)"
        guard !seenPresses.contains(mark) else { return }
        seenPresses.append(mark)
        if seenPresses.count > 64 { seenPresses.removeFirst() }

        let chars = press.key?.characters ?? ""
        let bare = press.key?.charactersIgnoringModifiers ?? ""
        let mods = press.key?.modifierFlags.rawValue ?? 0
        Probe.shared.log("press", press.timestamp, [
            "phase": phase, "usage": code, "chars": chars, "bare": bare, "mods": mods,
            "type": press.type.rawValue, "via": via,
        ], t: t)
        Probe.shared.noteKey([
            "t": t, "ets": press.timestamp, "src": "press", "phase": phase, "usage": code,
            "chars": chars, "mods": mods,
        ])
        Probe.shared.show("key \(phase) 0x\(String(code, radix: 16)) '\(chars)' mods \(modNames(press.key?.modifierFlags ?? []))")
        if press.phase == .began, let k = press.key { onKeyDown?(k) }
    }
}

func modNames(_ m: UIKeyModifierFlags) -> String {
    var s: [String] = []
    if m.contains(.command) { s.append("cmd") }
    if m.contains(.control) { s.append("ctrl") }
    if m.contains(.alternate) { s.append("opt") }
    if m.contains(.shift) { s.append("shift") }
    if m.contains(.alphaShift) { s.append("caps") }
    return s.isEmpty ? "-" : s.joined(separator: "+")
}

func phaseName(_ p: UITouch.Phase) -> String {
    switch p {
    case .began: return "began"
    case .moved: return "moved"
    case .stationary: return "stationary"
    case .ended: return "ended"
    case .cancelled: return "cancelled"
    case .regionEntered: return "regionEntered"
    case .regionMoved: return "regionMoved"
    case .regionExited: return "regionExited"
    @unknown default: return "phase\(p.rawValue)"
    }
}

func typeName(_ t: UITouch.TouchType) -> String {
    switch t {
    case .direct: return "direct"
    case .indirect: return "indirect"
    case .pencil: return "pencil"
    case .indirectPointer: return "indirectPointer"
    @unknown default: return "type\(t.rawValue)"
    }
}

func stateName(_ s: UIGestureRecognizer.State) -> String {
    switch s {
    case .possible: return "possible"
    case .began: return "began"
    case .changed: return "changed"
    case .ended: return "ended"
    case .cancelled: return "cancelled"
    case .failed: return "failed"
    @unknown default: return "state\(s.rawValue)"
    }
}

/// GameController's view of the hardware: unaccelerated mouse deltas and key usages.
final class RawHID {
    static let shared = RawHID()

    func start() {
        let c = NotificationCenter.default
        c.addObserver(forName: .GCKeyboardDidConnect, object: nil, queue: .main) { [weak self] _ in
            Probe.shared.log("gcdevice", nil, ["what": "keyboard", "on": true])
            self?.hookKeyboard()
        }
        c.addObserver(forName: .GCKeyboardDidDisconnect, object: nil, queue: .main) { _ in
            Probe.shared.log("gcdevice", nil, ["what": "keyboard", "on": false])
        }
        c.addObserver(forName: .GCMouseDidConnect, object: nil, queue: .main) { [weak self] n in
            Probe.shared.log("gcdevice", nil, ["what": "mouse", "on": true])
            if let m = n.object as? GCMouse { self?.hook(m) }
        }
        c.addObserver(forName: .GCMouseDidDisconnect, object: nil, queue: .main) { _ in
            Probe.shared.log("gcdevice", nil, ["what": "mouse", "on": false])
        }
        hookKeyboard()
        GCMouse.mice().forEach(hook)
    }

    private func hookKeyboard() {
        GCKeyboard.coalesced?.keyboardInput?.keyChangedHandler = { input, _, code, down in
            let t = CACurrentMediaTime()
            Probe.shared.log("gckey", input.lastEventTimestamp, ["usage": code.rawValue, "down": down], t: t)
            Probe.shared.noteKey(["t": t, "src": "gc", "phase": down ? "down" : "up", "usage": code.rawValue])
        }
    }

    private func hook(_ m: GCMouse) {
        guard let input = m.mouseInput else { return }
        input.mouseMovedHandler = { i, dx, dy in
            Probe.shared.log("gcmove", i.lastEventTimestamp, ["dx": dx, "dy": dy])
            Probe.shared.noteMouse(dx: Double(dx), dy: Double(dy))
        }
        input.scroll.valueChangedHandler = { [weak input] _, dx, dy in
            Probe.shared.log("gcscroll", input?.lastEventTimestamp, ["dx": dx, "dy": dy])
            Probe.shared.noteWheel(dx: Double(dx), dy: Double(dy))
        }
        func button(_ b: GCControllerButtonInput?, _ name: String) {
            b?.pressedChangedHandler = { [weak input] _, _, down in
                Probe.shared.log("gcbutton", input?.lastEventTimestamp, ["button": name, "down": down])
            }
        }
        button(input.leftButton, "left")
        button(input.rightButton, "right")
        button(input.middleButton, "middle")
        for (i, b) in (input.auxiliaryButtons ?? []).enumerated() { button(b, "aux\(i + 1)") }
    }
}
