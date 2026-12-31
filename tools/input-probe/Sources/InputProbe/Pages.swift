import UIKit

private func bigLabel(_ s: String, _ size: CGFloat, _ color: UIColor = .white) -> UILabel {
    let l = UILabel()
    l.text = s
    l.font = .monospacedSystemFont(ofSize: size, weight: .bold)
    l.textColor = color
    return l
}

final class ScrollPage: UIViewController, UITableViewDataSource {
    private let carousel = UIScrollView()
    private let table = UITableView()
    private(set) lazy var trackers = [ScrollTracker("list", table), ScrollTracker("carousel", carousel)]
    private let tile: CGFloat = 140

    override func viewDidLoad() {
        super.viewDidLoad()
        table.dataSource = self
        table.rowHeight = 60
        table.separatorStyle = .none
        table.backgroundColor = .black
        table.register(UITableViewCell.self, forCellReuseIdentifier: "row")
        for i in 0..<60 {
            let l = bigLabel("\(i)", 34)
            l.textAlignment = .center
            l.backgroundColor = i % 2 == 0 ? .systemIndigo : .systemTeal
            l.frame = CGRect(x: CGFloat(i) * tile, y: 0, width: tile, height: 90)
            carousel.addSubview(l)
        }
        carousel.contentSize = CGSize(width: 60 * tile, height: 90)
        carousel.contentInsetAdjustmentBehavior = .never
        view.addSubview(carousel)
        view.addSubview(table)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        carousel.frame = CGRect(x: 0, y: 0, width: view.bounds.width, height: 90)
        table.frame = CGRect(x: 0, y: 90, width: view.bounds.width, height: view.bounds.height - 90)
    }

    func tableView(_: UITableView, numberOfRowsInSection _: Int) -> Int { 5000 }

    func tableView(_ t: UITableView, cellForRowAt i: IndexPath) -> UITableViewCell {
        let c = t.dequeueReusableCell(withIdentifier: "row", for: i)
        c.selectionStyle = .none
        c.backgroundColor = i.row % 2 == 0 ? UIColor(white: 0.15, alpha: 1) : UIColor(white: 0.35, alpha: 1)
        c.textLabel?.text = "\(i.row)"
        c.textLabel?.textColor = .white
        c.textLabel?.font = .monospacedSystemFont(ofSize: 28, weight: .bold)
        return c
    }
}

final class KeysPage: UIViewController {
    private let list = bigLabel("press keys", 17)

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        list.numberOfLines = 0
        view.addSubview(list)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        list.frame = view.bounds.inset(by: view.safeAreaInsets).insetBy(dx: 12, dy: 8)
    }

    func refresh() {
        guard isViewLoaded else { return }
        let s = Probe.shared.recentKeys.suffix(16).reversed().map { e in
            let usage = (e["usage"] as? Int) ?? 0
            return "\(e["src"] ?? "") \(e["phase"] ?? "") 0x\(String(usage, radix: 16)) '\(e["chars"] ?? "")'"
        }.joined(separator: "\n")
        let text = s.isEmpty ? "press keys" : s
        if list.text != text { list.text = text }
    }
}

/// Reports presses it gets as first responder, before UIKit turns them into text.
private final class ProbeTextView: UITextView {
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        presses.forEach { InputTap.shared.saw($0, via: "text") }
        super.pressesBegan(presses, with: event)
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        presses.forEach { InputTap.shared.saw($0, via: "text") }
        super.pressesEnded(presses, with: event)
    }
}

final class TextPage: UIViewController, UITextViewDelegate {
    static let sample = """
        The quick brown fox jumps over the lazy dog.
        Second line: one two three four five.
        "Quotes" and 'single' -- dashes...
        numbers 0123456789 symbols !@#$%^&*()
        a longer line that wraps on a phone screen so that up and down arrows cross a soft line break
        last line
        """
    private let text = ProbeTextView()
    private let correct = UISwitch(), quotes = UISwitch(), caps = UISwitch()
    private(set) lazy var trackers = [ScrollTracker("text", text)]

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        text.font = .monospacedSystemFont(ofSize: 20, weight: .regular)
        text.backgroundColor = .white
        text.textColor = .black
        text.text = Self.sample
        text.delegate = self
        applyTraits()
        let row = UIStackView()
        row.spacing = 6
        row.distribution = .equalSpacing
        for (s, name) in [(correct, "Corr"), (quotes, "Smart"), (caps, "Caps")] {
            s.addAction(UIAction { [weak self] _ in self?.applyTraits() }, for: .valueChanged)
            let pair = UIStackView(arrangedSubviews: [bigLabel(name, 13), s])
            pair.spacing = 4
            pair.alignment = .center
            row.addArrangedSubview(pair)
        }
        for v in [row, text] {
            v.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(v)
        }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: view.topAnchor, constant: 6),
            row.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 10),
            row.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -10),
            text.topAnchor.constraint(equalTo: row.bottomAnchor, constant: 6),
            text.leadingAnchor.constraint(equalTo: g.leadingAnchor),
            text.trailingAnchor.constraint(equalTo: g.trailingAnchor),
            text.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
    }

    private func applyTraits() {
        text.autocorrectionType = correct.isOn ? .yes : .no
        text.spellCheckingType = correct.isOn ? .yes : .no
        text.inlinePredictionType = correct.isOn ? .yes : .no
        text.smartQuotesType = quotes.isOn ? .yes : .no
        text.smartDashesType = quotes.isOn ? .yes : .no
        text.smartInsertDeleteType = quotes.isOn ? .yes : .no
        text.autocapitalizationType = caps.isOn ? .sentences : .none
        if text.isFirstResponder { text.reloadInputViews() }
        Probe.shared.log("texttraits", nil, [
            "autocorrect": correct.isOn, "smart": quotes.isOn, "caps": caps.isOn,
        ])
    }

    func focus() { text.becomeFirstResponder() }

    func restore() {
        guard isViewLoaded else { return }
        text.text = Self.sample
        logText("restore")
    }

    private func logText(_ why: String) {
        let s = text.text ?? "", h = fnv1a(s), len = (s as NSString).length
        Probe.shared.log("text", nil, ["why": why, "len": len, "hash": h, "text": s])
        Probe.shared.noteState("text", ["len": len, "hash": h, "text": s] as [String: Any])
    }

    func textView(_: UITextView, shouldChangeTextIn r: NSRange, replacementText s: String) -> Bool {
        Probe.shared.log("edit", nil, ["at": r.location, "del": r.length, "ins": s])
        return true
    }

    func textViewDidChange(_: UITextView) { logText("change") }

    func textViewDidChangeSelection(_ v: UITextView) {
        let r = v.selectedRange
        let picked = r.length > 0 ? (v.text as NSString).substring(with: r) : ""
        Probe.shared.log("selection", nil, ["at": r.location, "len": r.length, "text": picked])
        Probe.shared.noteState("selection", ["at": r.location, "len": r.length] as [String: Any])
    }
}

final class PagerPage: UIViewController, UIPageViewControllerDataSource, UIPageViewControllerDelegate {
    private let pager = UIPageViewController(transitionStyle: .scroll, navigationOrientation: .horizontal)
    private(set) var trackers: [ScrollTracker] = []

    private final class Page: UIViewController {
        let number: Int
        init(_ n: Int) {
            number = n
            super.init(nibName: nil, bundle: nil)
        }
        required init?(coder _: NSCoder) { nil }

        override func viewDidLoad() {
            super.viewDidLoad()
            view.backgroundColor = UIColor(hue: CGFloat(number) / 10, saturation: 0.8, brightness: 0.5, alpha: 1)
            let l = bigLabel("\(number)", 160)
            l.textAlignment = .center
            l.frame = view.bounds
            l.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            view.addSubview(l)
        }
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        pager.dataSource = self
        pager.delegate = self
        addChild(pager)
        pager.view.frame = view.bounds
        pager.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(pager.view)
        pager.didMove(toParent: self)
        pager.setViewControllers([Page(1)], direction: .forward, animated: false)
        if let s = pager.view.subviews.compactMap({ $0 as? UIScrollView }).first {
            trackers = [ScrollTracker("pager", s)]
        }
    }

    private func page(_ n: Int) -> UIViewController? { (1...10).contains(n) ? Page(n) : nil }

    func pageViewController(_: UIPageViewController, viewControllerBefore v: UIViewController) -> UIViewController? {
        page((v as! Page).number - 1)
    }

    func pageViewController(_: UIPageViewController, viewControllerAfter v: UIViewController) -> UIViewController? {
        page((v as! Page).number + 1)
    }

    func pageViewController(_: UIPageViewController, willTransitionTo v: [UIViewController]) {
        Probe.shared.log("page", nil, ["what": "start", "to": (v.first as? Page)?.number ?? 0])
    }

    func pageViewController(
        _ p: UIPageViewController, didFinishAnimating _: Bool,
        previousViewControllers old: [UIViewController], transitionCompleted done: Bool
    ) {
        let now = (p.viewControllers?.first as? Page)?.number ?? 0
        Probe.shared.log("page", nil, [
            "what": "end", "from": (old.first as? Page)?.number ?? 0, "page": now, "completed": done,
        ])
        Probe.shared.noteState("page", now)
        Probe.shared.show("page \(now) \(done ? "turned" : "sprang back")")
    }
}

final class DragPage: UIViewController, UIGestureRecognizerDelegate {
    private let box = bigLabel("drag", 24, .black)
    private var start = CGPoint.zero
    private var placed = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(white: 0.12, alpha: 1)
        view.isMultipleTouchEnabled = true
        box.textAlignment = .center
        box.backgroundColor = .systemYellow
        box.isUserInteractionEnabled = true
        box.bounds = CGRect(x: 0, y: 0, width: 140, height: 140)
        view.addSubview(box)
        let drag = UIPanGestureRecognizer(target: self, action: #selector(dragged(_:)))
        drag.maximumNumberOfTouches = 1
        box.addGestureRecognizer(drag)
        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(pinched(_:)))
        let turn = UIRotationGestureRecognizer(target: self, action: #selector(turned(_:)))
        for g in [pinch, turn] {
            g.delegate = self
            view.addGestureRecognizer(g)
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        if !placed || !view.bounds.contains(box.center) {
            placed = true
            box.center = CGPoint(x: view.bounds.midX, y: view.bounds.midY)
        }
    }

    func gestureRecognizer(
        _: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith _: UIGestureRecognizer
    ) -> Bool { true }

    @objc private func dragged(_ g: UIPanGestureRecognizer) {
        if g.state == .began { start = box.center }
        let t = g.translation(in: view), v = g.velocity(in: view)
        box.center = CGPoint(x: start.x + t.x, y: start.y + t.y)
        let c = view.convert(box.center, to: nil)
        Probe.shared.log("drag", InputTap.shared.lastEvent, [
            "state": stateName(g.state), "tx": t.x, "ty": t.y, "vx": v.x, "vy": v.y,
            "boxX": c.x, "boxY": c.y,
        ])
        Probe.shared.noteState("box", ["x": c.x, "y": c.y] as [String: Any])
    }

    @objc private func pinched(_ g: UIPinchGestureRecognizer) {
        Probe.shared.log("pinch", InputTap.shared.lastEvent, [
            "state": stateName(g.state), "scale": g.scale, "velocity": g.velocity,
            "touches": g.numberOfTouches,
        ])
        Probe.shared.show(String(format: "pinch %.3f", g.scale))
        let side = min(max(140 * g.scale, 40), 400)
        box.bounds = CGRect(x: 0, y: 0, width: side, height: side)
    }

    @objc private func turned(_ g: UIRotationGestureRecognizer) {
        Probe.shared.log("rotate", InputTap.shared.lastEvent, ["state": stateName(g.state), "radians": g.rotation])
    }
}

/// Small real buttons, 30 pt with 60 pt between centres: does a tap count as a press of the button?
/// The bottom row has a context menu, for the hold limit.
final class ButtonPage: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        for row in 0..<10 {
            for col in 0..<6 {
                let b = UIButton(type: .system)
                let id = row * 6 + col
                b.setTitle("\(id)", for: .normal)
                b.backgroundColor = .darkGray
                b.frame = CGRect(x: 49 + col * 60, y: 45 + row * 60, width: 30, height: 30)
                for (e, name) in [(UIControl.Event.touchDown, "down"), (.touchUpInside, "press"), (.touchCancel, "cancel"), (.touchUpOutside, "outside")] {
                    b.addAction(UIAction { _ in Probe.shared.log("button", nil, ["id": id, "what": name]) }, for: e)
                }
                if row == 9 {
                    b.menu = UIMenu(children: [UIAction(title: "nothing") { _ in }])
                    b.addAction(UIAction { _ in Probe.shared.log("button", nil, ["id": id, "what": "menu"]) }, for: .menuActionTriggered)
                }
                view.addSubview(b)
            }
        }
    }
}
