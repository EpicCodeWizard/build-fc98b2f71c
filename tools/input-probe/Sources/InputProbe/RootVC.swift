import UIKit

final class RootVC: UIViewController, UIGestureRecognizerDelegate {
    private let tabs = ["1 Taps", "2 Scroll", "3 Keys", "4 Text", "5 Pager", "6 Drag", "7 Btn"]
    private lazy var segments = UISegmentedControl(items: tabs)
    private let header = UIView()
    private let lastLabel = UILabel()
    private let countLabel = UILabel()
    private let content = UIView()
    private let crosses = CrossView()
    private let square = CALayer()
    private var link: CADisplayLink?
    private var labelTime = 0.0
    private var current = 0

    private let scrollPage = ScrollPage()
    private let keysPage = KeysPage()
    private let textPage = TextPage()
    private let pagerPage = PagerPage()
    private let dragPage = DragPage()
    private let buttonPage = ButtonPage()
    private lazy var tapsPage: UIViewController = {
        let v = UIViewController()
        v.view.backgroundColor = UIColor(white: 0.12, alpha: 1)
        v.view.isMultipleTouchEnabled = true
        return v
    }()
    private lazy var pages: [UIViewController] = [
        tapsPage, scrollPage, keysPage, textPage, pagerPage, dragPage, buttonPage,
    ]

    override var canBecomeFirstResponder: Bool { true }
    override var prefersStatusBarHidden: Bool { true }
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .all }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        buildHeader()
        view.insertSubview(content, at: 0)
        crosses.isUserInteractionEnabled = false
        crosses.backgroundColor = .clear
        view.addSubview(crosses)
        square.backgroundColor = UIColor.blue.cgColor
        square.zPosition = 1000
        view.layer.addSublayer(square)
        addRecognisers()

        Probe.shared.onSquare = { [weak self] on in
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            self?.square.backgroundColor = (on ? UIColor.yellow : UIColor.blue).cgColor
            CATransaction.commit()
        }
        InputTap.shared.onTouch = { [weak self] p, phase in
            guard let self, self.current == 0, phase == .began else { return }
            self.crosses.add(p)
        }
        InputTap.shared.onKeyDown = { [weak self] key in
            guard let self, self.current == 0, key.keyCode == .keyboardR,
                key.modifierFlags.isDisjoint(with: [.command, .control, .alternate])
            else { return }
            self.reset("r key")
        }
        for (n, label) in [
            (UIResponder.keyboardWillShowNotification, "willShow"),
            (UIResponder.keyboardDidHideNotification, "didHide"),
        ] {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: nil) { note in
                let f = (note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect) ?? .zero
                Probe.shared.log("softkeyboard", nil, ["what": label, "y": f.minY, "h": f.height])
            }
        }
        NotificationCenter.default.addObserver(forName: UIScreen.capturedDidChangeNotification, object: nil, queue: nil) { _ in
            Probe.shared.log("captured", nil, ["on": UIScreen.main.isCaptured, "screens": UIScreen.screens.count])
        }
        let l = CADisplayLink(target: self, selector: #selector(tick))
        l.preferredFrameRateRange = CAFrameRateRange(minimum: 80, maximum: 120, preferred: 120)
        l.add(to: .main, forMode: .common)
        link = l
        select(0)
    }

    private func buildHeader() {
        header.backgroundColor = .black
        lastLabel.font = .monospacedSystemFont(ofSize: 22, weight: .bold)
        lastLabel.textColor = .white
        countLabel.font = .monospacedSystemFont(ofSize: 15, weight: .bold)
        countLabel.textColor = .yellow
        for l in [lastLabel, countLabel] {
            l.adjustsFontSizeToFitWidth = true
            l.minimumScaleFactor = 0.5
            header.addSubview(l)
        }
        segments.overrideUserInterfaceStyle = .dark
        segments.selectedSegmentIndex = 0
        segments.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            self.select(self.segments.selectedSegmentIndex)
        }, for: .valueChanged)
        header.addSubview(segments)
        view.addSubview(header)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let safe = view.safeAreaInsets
        let left = max(8, safe.left), width = view.bounds.width - left - max(8, safe.right)
        let top = max(8, safe.top)
        header.frame = CGRect(x: 0, y: 0, width: view.bounds.width, height: top + 94)
        lastLabel.frame = CGRect(x: left, y: top, width: width, height: 30)
        countLabel.frame = CGRect(x: left, y: top + 30, width: width, height: 22)
        segments.frame = CGRect(x: left, y: top + 56, width: width, height: 34)
        content.frame = view.bounds.inset(by: UIEdgeInsets(top: header.frame.height, left: 0, bottom: 0, right: 0))
        for p in children { p.view.frame = content.bounds }
        crosses.frame = view.bounds
        let px = 8 / traitCollection.displayScale
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        square.frame = CGRect(x: 0, y: 0, width: px, height: px)
        CATransaction.commit()
        logScreen()
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        view.setNeedsLayout()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if current != 3 { becomeFirstResponder() }
        logScreen()
    }

    private var lastScreen = ""

    private func logScreen() {
        guard let w = view.window, let scene = w.windowScene else { return }
        let o: String
        switch scene.interfaceOrientation {
        case .portrait: o = "portrait"
        case .portraitUpsideDown: o = "portraitUpsideDown"
        case .landscapeLeft: o = "landscapeLeft"
        case .landscapeRight: o = "landscapeRight"
        default: o = "unknown"
        }
        let i = view.safeAreaInsets, s = scene.screen
        let d: [String: Any] = [
            "orientation": o, "w": w.bounds.width, "h": w.bounds.height, "scale": s.scale,
            "nativeW": s.nativeBounds.width, "nativeH": s.nativeBounds.height,
            "nativeScale": s.nativeScale, "maxFps": s.maximumFramesPerSecond,
            "safe": [i.top, i.left, i.bottom, i.right] as [CGFloat],
            "contentY": content.frame.minY,
        ]
        var key = ""
        JSON.write(d, &key)
        guard key != lastScreen else { return }
        lastScreen = key
        Probe.shared.log("screen", nil, ["info": d])
        Probe.shared.noteState("screen", d)
    }

    // MARK: tabs and reset

    override var keyCommands: [UIKeyCommand]? {
        var c = (1...7).map {
            UIKeyCommand(input: "\($0)", modifierFlags: .command, action: #selector(tabCommand(_:)))
        }
        c.append(UIKeyCommand(input: "r", modifierFlags: .command, action: #selector(resetCommand)))
        c.forEach { $0.wantsPriorityOverSystemBehavior = true }
        return c
    }

    @objc private func tabCommand(_ c: UIKeyCommand) {
        guard let n = c.input.flatMap({ Int($0) }) else { return }
        Probe.shared.log("command", nil, ["input": "cmd+\(n)"])
        select(n - 1)
    }

    @objc private func resetCommand() { reset("cmd+r") }

    private func select(_ i: Int) {
        guard pages.indices.contains(i) else { return }
        current = i
        segments.selectedSegmentIndex = i
        for p in children {
            p.willMove(toParent: nil)
            p.view.removeFromSuperview()
            p.removeFromParent()
        }
        let p = pages[i]
        addChild(p)
        p.view.frame = content.bounds
        content.addSubview(p.view)
        p.didMove(toParent: self)
        crosses.isHidden = i != 0
        trackers.forEach { $0.rebase() }
        if i == 3 { textPage.focus() } else { becomeFirstResponder() }
        Probe.shared.log("tab", nil, ["tab": i + 1, "name": tabs[i]])
        Probe.shared.noteState("tab", i + 1)
    }

    private func reset(_ why: String) {
        Probe.shared.log("reset", nil, ["by": why])
        Probe.shared.openNewFile(reason: why)
        crosses.clear()
        trackers.forEach { $0.rebase() }
        lastScreen = ""
        logScreen()
        Probe.shared.log("tab", nil, ["tab": current + 1, "name": tabs[current]])
        textPage.restore()
        keysPage.refresh()
    }

    // MARK: per frame

    private var trackers: [ScrollTracker] {
        switch current {
        case 1: return scrollPage.trackers
        case 3: return textPage.trackers
        case 4: return pagerPage.trackers
        default: return []
        }
    }

    @objc private func tick(_ l: CADisplayLink) {
        for t in trackers { t.tick(l) }
        let p = Probe.shared
        p.saveSummary()
        guard l.timestamp - labelTime > 1.0 / 30 else { return }
        labelTime = l.timestamp
        let c = p.counts
        let mouse = (c["gcmove"] ?? 0) + (c["gcbutton"] ?? 0) + (c["gcscroll"] ?? 0)
        let counts = "#\(p.seq) T\(c["touch"] ?? 0) H\(c["hover"] ?? 0) S\((c["pan"] ?? 0)) K\(c["press"] ?? 0) M\(mouse) \(p.fileName)"
        if lastLabel.text != p.lastLine { lastLabel.text = p.lastLine }
        if countLabel.text != counts { countLabel.text = counts }
        if current == 2 { keysPage.refresh() }
    }

    // MARK: recognisers over the whole screen

    private func addRecognisers() {
        // two pans that take no touches: together they cover scroll mask .all, and which one
        // fires tells a wheel (discrete) from a trackpad (continuous)
        for (mask, name) in [(UIScrollTypeMask.discrete, "discrete"), (.continuous, "continuous")] {
            let g = UIPanGestureRecognizer(target: self, action: #selector(scrolled(_:)))
            g.allowedScrollTypesMask = mask
            g.allowedTouchTypes = []
            g.name = name
            attach(g)
        }
        attach(UIHoverGestureRecognizer(target: self, action: #selector(hovered(_:))))
        let two = UITapGestureRecognizer(target: self, action: #selector(twoFingerTap))
        two.numberOfTouchesRequired = 2
        attach(two)
    }

    private func attach(_ g: UIGestureRecognizer) {
        g.cancelsTouchesInView = false
        g.delegate = self
        view.addGestureRecognizer(g)
    }

    func gestureRecognizer(
        _: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith _: UIGestureRecognizer
    ) -> Bool { true }

    @objc private func scrolled(_ g: UIPanGestureRecognizer) {
        let tr = g.translation(in: view), v = g.velocity(in: view), p = g.location(in: view)
        Probe.shared.log("pan", InputTap.shared.lastEvent, [
            "src": g.name ?? "", "state": stateName(g.state), "tx": tr.x, "ty": tr.y,
            "vx": v.x, "vy": v.y, "x": p.x, "y": p.y, "mods": g.modifierFlags.rawValue,
        ])
        if current != 1 {
            Probe.shared.show(String(format: "scroll %@ %.1f, %.1f", g.name ?? "", tr.x, tr.y))
        }
    }

    @objc private func hovered(_ g: UIHoverGestureRecognizer) {
        let p = g.location(in: view)
        Probe.shared.log("hover", InputTap.shared.lastEvent, [
            "state": stateName(g.state), "x": p.x, "y": p.y,
            "buttons": g.buttonMask.rawValue, "mods": g.modifierFlags.rawValue,
        ])
        Probe.shared.noteState("pointer", ["x": p.x, "y": p.y, "state": stateName(g.state)] as [String: Any])
        Probe.shared.show(String(format: "hover %.1f, %.1f", p.x, p.y))
    }

    @objc private func twoFingerTap() {
        if current != 5 { reset("two-finger tap") }
    }

    // MARK: presses that reach the end of the responder chain

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        presses.forEach { InputTap.shared.saw($0, via: "responder") }
        super.pressesBegan(presses, with: event)
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        presses.forEach { InputTap.shared.saw($0, via: "responder") }
        super.pressesEnded(presses, with: event)
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        presses.forEach { InputTap.shared.saw($0, via: "responder") }
        super.pressesCancelled(presses, with: event)
    }
}

/// A 1 pt cross at every touch down, over everything else.
final class CrossView: UIView {
    private var points: [CGPoint] = []

    func add(_ p: CGPoint) {
        points.append(p)
        if points.count > 300 { points.removeFirst() }
        setNeedsDisplay()
    }

    func clear() {
        points = []
        setNeedsDisplay()
    }

    override func draw(_: CGRect) {
        guard let c = UIGraphicsGetCurrentContext() else { return }
        c.setLineWidth(1)
        for (i, p) in points.enumerated() {
            c.setStrokeColor((i == points.count - 1 ? UIColor.green : UIColor.white).cgColor)
            c.strokeLineSegments(between: [
                CGPoint(x: p.x - 12, y: p.y), CGPoint(x: p.x + 12, y: p.y),
                CGPoint(x: p.x, y: p.y - 12), CGPoint(x: p.x, y: p.y + 12),
            ])
        }
    }
}
