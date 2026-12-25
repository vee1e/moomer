import Cocoa
import QuartzCore

@_silgen_name("CGDisplayCreateImage")
private func cgDisplayCreateImage(_ display: CGDirectDisplayID) -> CGImage?

private let launchers: Set<String> = [
    "moomer", "terminal", "iterm2", "iterm", "alacritty", "kitty", "wezterm", "ghostty",
    "raycast", "alfred", "alfred 4", "alfred 5", "keyboard maestro",
    "keyboard maestro engine", "hazel", "automator", "script editor", "finder",
]

struct ViewState {
    var zoom: CGFloat = 1.0
    var offset: CGPoint = .zero

    mutating func applyZoom(factor: CGFloat, pivot: CGPoint) {
        let next = min(max(zoom * factor, 0.1), 10.0)
        let ratio = next / zoom
        zoom = next
        offset.x = pivot.x - (pivot.x - offset.x) * ratio
        offset.y = pivot.y - (pivot.y - offset.y) * ratio
    }
}

private func isLauncher(_ name: String) -> Bool { launchers.contains(name.lowercased()) }

private func resolvePreviousAppPID() -> pid_t? {
    if let front = NSWorkspace.shared.frontmostApplication,
       let name = front.localizedName, !isLauncher(name) { return front.processIdentifier }
    guard let list = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
    ) as? [[String: Any]] else { return nil }
    for info in list {
        guard (info[kCGWindowLayer as String] as? Int) == 0,
              let owner = info[kCGWindowOwnerName as String] as? String, !owner.isEmpty,
              let pid = info[kCGWindowOwnerPID as String] as? pid_t, pid > 0,
              !isLauncher(owner) else { continue }
        return pid
    }
    return nil
}

final class OverlayWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

final class OverlayView: NSView, NSWindowDelegate {
    private let imgLayer = CALayer()
    private let scale: CGFloat
    private var state = ViewState()
    private var lastDrag: CGPoint?
    private let prevPID: pid_t?
    private let guardUntil = CACurrentMediaTime() + 1.5
    private var reclaims = 0

    init(frame: NSRect, scale: CGFloat, prevPID: pid_t?) {
        self.scale = scale
        self.prevPID = prevPID
        super.init(frame: frame)
        let root = CALayer()
        root.backgroundColor = CGColor.black; root.masksToBounds = true
        imgLayer.anchorPoint = .zero; imgLayer.position = .zero
        imgLayer.bounds = CGRect(origin: .zero, size: frame.size)
        imgLayer.contentsScale = scale; imgLayer.contentsGravity = .resize
        imgLayer.magnificationFilter = .linear; imgLayer.minificationFilter = .trilinear
        root.addSublayer(imgLayer)
        layer = root; wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError() }
    override var acceptsFirstResponder: Bool { true }

    func present(image: CGImage, pulseAt point: CGPoint) {
        guard let root = layer else { return }
        let accent = NSColor.controlAccentColor.cgColor
        let startPath = CGPath(ellipseIn: CGRect(x: -14, y: -14, width: 28, height: 28), transform: nil)
        let endPath = CGPath(ellipseIn: CGRect(x: -58, y: -58, width: 116, height: 116), transform: nil)

        let halo = CAShapeLayer()
        halo.position = point; halo.contentsScale = scale; halo.path = endPath
        halo.fillColor = nil; halo.strokeColor = CGColor(gray: 0, alpha: 0.35); halo.lineWidth = 5.5; halo.opacity = 0

        let ring = CAShapeLayer()
        ring.position = point; ring.contentsScale = scale; ring.path = endPath
        ring.fillColor = accent.copy(alpha: 0.14); ring.strokeColor = accent; ring.lineWidth = 3.0; ring.opacity = 0

        let pathAnim = CABasicAnimation(keyPath: "path")
        pathAnim.fromValue = startPath; pathAnim.toValue = endPath
        let fadeAnim = CABasicAnimation(keyPath: "opacity")
        fadeAnim.fromValue = 0.95; fadeAnim.toValue = 0.0
        let group = CAAnimationGroup()
        group.animations = [pathAnim, fadeAnim]; group.duration = 0.30
        group.timingFunction = CAMediaTimingFunction(name: .easeOut)
        group.fillMode = .forwards; group.isRemovedOnCompletion = false

        CATransaction.begin(); CATransaction.setDisableActions(true)
        imgLayer.contents = image
        root.addSublayer(halo); root.addSublayer(ring)
        halo.add(group, forKey: "pulse"); ring.add(group, forKey: "pulse")
        CATransaction.commit(); CATransaction.flush()

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) {
            CATransaction.begin(); CATransaction.setDisableActions(true)
            halo.removeFromSuperlayer(); ring.removeFromSuperlayer()
            CATransaction.commit()
        }
    }

    private func updateTransform() {
        CATransaction.begin(); CATransaction.setDisableActions(true)
        imgLayer.setAffineTransform(
            CGAffineTransform(a: state.zoom, b: 0, c: 0, d: state.zoom, tx: state.offset.x, ty: state.offset.y)
        )
        CATransaction.commit()
    }

    private func quit() {
        window?.orderOut(nil)
        if let pid = prevPID { NSRunningApplication(processIdentifier: pid)?.activate() }
        NSApp.terminate(nil)
    }

    override func scrollWheel(with event: NSEvent) {
        guard event.momentumPhase.isEmpty, abs(event.scrollingDeltaY) > 0.01 else { return }
        let scale: CGFloat = event.hasPreciseScrollingDeltas ? 0.01 : 0.1
        state.applyZoom(factor: exp(event.scrollingDeltaY * scale), pivot: event.locationInWindow)
        updateTransform()
    }

    override func magnify(with event: NSEvent) {
        state.applyZoom(factor: exp(event.magnification), pivot: event.locationInWindow)
        updateTransform()
    }

    override func mouseDown(with event: NSEvent) { lastDrag = event.locationInWindow }
    override func mouseUp(with event: NSEvent) { lastDrag = nil }
    override func mouseDragged(with event: NSEvent) {
        let p = event.locationInWindow
        if let prev = lastDrag {
            state.offset.x += p.x - prev.x; state.offset.y += p.y - prev.y
            updateTransform()
        }
        lastDrag = p
    }

    override func keyDown(with event: NSEvent) {
        let ch = event.charactersIgnoringModifiers?.lowercased()
        if event.keyCode == 53 || ch == "q" { quit(); return }
        if ch == "0" || ch == "r" { state = ViewState(); updateTransform(); return }
        if ch == "=" || ch == "+" || ch == "-" {
            let pivot = window?.mouseLocationOutsideOfEventStream ?? CGPoint(x: bounds.midX, y: bounds.midY)
            state.applyZoom(factor: ch == "-" ? 0.8 : 1.25, pivot: pivot)
            updateTransform()
        }
    }

    func windowDidResignKey(_ notification: Notification) {
        guard CACurrentMediaTime() < guardUntil, reclaims < 8 else { return }
        reclaims += 1
        NSApp.activate(ignoringOtherApps: true); window?.makeKeyAndOrderFront(nil)
    }
}

if CommandLine.arguments.contains("--test") {
    precondition(isLauncher("Raycast") && isLauncher("ghostty") && !isLauncher("Firefox"))
    var v = ViewState()
    v.applyZoom(factor: 0.001, pivot: CGPoint(x: 100, y: 100)); precondition(abs(v.zoom - 0.1) < 1e-6)
    v = ViewState(); v.applyZoom(factor: 1000, pivot: CGPoint(x: 100, y: 100)); precondition(abs(v.zoom - 10.0) < 1e-6)
    v = ViewState(zoom: 1.5, offset: CGPoint(x: 40, y: -10))
    let pivot = CGPoint(x: 200, y: 120)
    let sx0 = (pivot.x - v.offset.x) / v.zoom, sy0 = (pivot.y - v.offset.y) / v.zoom
    v.applyZoom(factor: 2.0, pivot: pivot)
    precondition(abs((pivot.x - v.offset.x) / v.zoom - sx0) < 1e-6 && abs((pivot.y - v.offset.y) / v.zoom - sy0) < 1e-6)
    print("ok"); exit(0)
}

let cursor = CGEvent(source: nil)?.location ?? .zero
var dispID: CGDirectDisplayID = 0, dispCount: UInt32 = 0
CGGetDisplaysWithPoint(cursor, 1, &dispID, &dispCount)
if dispCount == 0 { dispID = CGMainDisplayID() }

var captured: CGImage?
let captureGroup = DispatchGroup(); captureGroup.enter()
DispatchQueue.global(qos: .userInteractive).async { captured = cgDisplayCreateImage(dispID); captureGroup.leave() }

let app = NSApplication.shared
app.setActivationPolicy(.accessory); app.finishLaunching()
let prevPID = resolvePreviousAppPID()
let screen = NSScreen.screens.first {
    ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? UInt32) == dispID
} ?? NSScreen.main ?? NSScreen.screens[0]

let win = OverlayWindow(contentRect: screen.frame, styleMask: .borderless, backing: .buffered, defer: false)
win.setFrame(screen.frame, display: false)
win.level = .screenSaver; win.colorSpace = screen.colorSpace
win.backgroundColor = .black; win.isOpaque = true; win.hasShadow = false
win.hidesOnDeactivate = false; win.animationBehavior = .none
win.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]

let view = OverlayView(frame: CGRect(origin: .zero, size: screen.frame.size), scale: screen.backingScaleFactor, prevPID: prevPID)
win.contentView = view; win.delegate = view; win.makeFirstResponder(view)

captureGroup.wait()
guard let image = captured else {
    fputs("moomer: failed to capture display \(dispID) (check Screen Recording permission)\n", stderr)
    exit(1)
}
let mouse = NSEvent.mouseLocation
view.present(image: image, pulseAt: CGPoint(x: mouse.x - screen.frame.origin.x, y: mouse.y - screen.frame.origin.y))
app.activate(ignoringOtherApps: true)
win.orderFrontRegardless(); win.makeKeyAndOrderFront(nil)
app.run()
