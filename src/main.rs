use pixels::{Pixels, SurfaceTexture};
use screenshots::Screen;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;
use winit::{
    dpi::PhysicalPosition,
    event::{ElementState, Event, MouseScrollDelta, TouchPhase, VirtualKeyCode, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};

/// Dual log: stderr + /tmp/moomer.log (so hotkey / Raycast launches still leave a trail).
static LOG_FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
static START: Mutex<Option<Instant>> = Mutex::new(None);

fn log_init() {
    let now = Instant::now();
    *START.lock().unwrap() = Some(now);

    match OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/moomer.log")
    {
        Ok(mut f) => {
            let _ = writeln!(
                f,
                "\n========== moomer start {} ==========",
                chrono_like_now()
            );
            *LOG_FILE.lock().unwrap() = Some(f);
        }
        Err(e) => {
            eprintln!("[moomer] WARNING: could not open /tmp/moomer.log: {e}");
        }
    }
    log("log_init: writing to stderr + /tmp/moomer.log");
}

fn chrono_like_now() -> String {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => format!("unix_ms={}", d.as_millis()),
        Err(_) => "unix_ms=?".into(),
    }
}

fn log(msg: impl AsRef<str>) {
    let msg = msg.as_ref();
    let ms = START
        .lock()
        .ok()
        .and_then(|g| g.map(|s| s.elapsed().as_millis()))
        .unwrap_or(0);
    let line = format!("[moomer +{ms:>5}ms] {msg}");
    eprintln!("{line}");
    if let Ok(mut guard) = LOG_FILE.lock() {
        if let Some(f) = guard.as_mut() {
            let _ = writeln!(f, "{line}");
            let _ = f.flush();
        }
    }
}

fn is_launcher_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "moomer"
            | "terminal"
            | "iterm2"
            | "iterm"
            | "alacritty"
            | "kitty"
            | "wezterm"
            | "ghostty"
            | "raycast"
            | "alfred"
            | "alfred 4"
            | "alfred 5"
            | "keyboard maestro"
            | "keyboard maestro engine"
            | "hazel"
            | "automator"
            | "script editor"
            | "finder" // sometimes transient
    )
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{is_launcher_name, log};
    use cocoa::appkit::{
        NSApp, NSApplication, NSApplicationActivateIgnoringOtherApps,
        NSApplicationActivationPolicyAccessory, NSRunningApplication, NSWindow,
        NSWindowCollectionBehavior,
    };
    use cocoa::base::{id, nil, NO, YES};
    use cocoa::foundation::{NSInteger, NSString};
    use objc::{class, msg_send, sel, sel_impl};
    use winit::platform::macos::WindowExtMacOS;
    use winit::window::Window;

    /// Snapshot of the app that was frontmost when moomer launched.
    #[derive(Clone, Debug)]
    pub struct PreviousApp {
        pub pid: i32,
        pub name: String,
    }

    fn nsstring_to_string(ns: id) -> Option<String> {
        if ns == nil {
            return None;
        }
        unsafe {
            let cstr = ns.UTF8String();
            if cstr.is_null() {
                return None;
            }
            Some(
                std::ffi::CStr::from_ptr(cstr)
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    unsafe fn class_name(obj: id) -> String {
        if obj == nil {
            return "<nil>".into();
        }
        let name: id = msg_send![obj, className];
        nsstring_to_string(name).unwrap_or_else(|| "<unknown>".into())
    }

    unsafe fn dump_window_state(label: &str, ns_window: id) {
        if ns_window == nil {
            log(format!("{label}: ns_window is nil"));
            return;
        }
        let level: NSInteger = ns_window.level();
        let behavior = ns_window.collectionBehavior();
        let is_visible: bool = msg_send![ns_window, isVisible];
        let is_key: bool = msg_send![ns_window, isKeyWindow];
        let is_main: bool = msg_send![ns_window, isMainWindow];
        let hides: bool = msg_send![ns_window, hidesOnDeactivate];
        let alpha: f64 = msg_send![ns_window, alphaValue];
        let number: NSInteger = msg_send![ns_window, windowNumber];
        let frame: cocoa::foundation::NSRect = msg_send![ns_window, frame];
        let occlusion: NSInteger = msg_send![ns_window, occlusionState];
        let occlusion_visible = (occlusion & 2) != 0;

        log(format!(
            "{label}: class={} win#={} level={} behavior=0x{:x} visible={} key={} main={} hidesOnDeactivate={} alpha={:.2} occlusionState={} (visible_bit={}) frame=({:.0},{:.0} {:.0}x{:.0})",
            class_name(ns_window),
            number,
            level,
            behavior.bits(),
            is_visible,
            is_key,
            is_main,
            hides,
            alpha,
            occlusion,
            occlusion_visible,
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        ));
    }

    fn proc_name(pid: i32) -> String {
        // Prefer NSRunningApplication localizedName; fall back to libproc.
        unsafe {
            let app = NSRunningApplication::runningApplicationWithProcessIdentifier(nil, pid);
            if app != nil {
                if let Some(n) = nsstring_to_string(msg_send![app, localizedName]) {
                    if !n.is_empty() {
                        return n;
                    }
                }
            }
            let mut buf = [0u8; 1024];
            let n = libc::proc_name(
                pid,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len() as u32,
            );
            if n > 0 {
                let len = (n as usize).min(buf.len());
                return String::from_utf8_lossy(&buf[..len])
                    .trim_end_matches('\0')
                    .to_string();
            }
            "?".into()
        }
    }

    fn proc_bundle(pid: i32) -> Option<String> {
        unsafe {
            let app = NSRunningApplication::runningApplicationWithProcessIdentifier(nil, pid);
            if app == nil {
                return None;
            }
            nsstring_to_string(msg_send![app, bundleIdentifier])
        }
    }

    /// Walk parents so Raycast is visible even when immediate parent is `zsh`/`bash`.
    pub fn log_process_context() {
        unsafe {
            let pid = libc::getpid();
            let args: Vec<String> = std::env::args().collect();
            let cwd = std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "?".into());
            let exe = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "?".into());
            log(format!("process: pid={pid} exe={exe}"));
            log(format!("process: cwd={cwd}"));
            log(format!("process: args={args:?}"));

            let mut cur = libc::getppid();
            for depth in 1..=6 {
                if cur <= 1 {
                    break;
                }
                let name = proc_name(cur);
                let bundle = proc_bundle(cur);
                log(format!(
                    "process: ancestor[{depth}] pid={cur} name={name:?} bundle={bundle:?}"
                ));
                // next parent via sysctl KERN_PROC_PID is heavier; use libproc path.
                let mut info: libc::proc_bsdinfo = std::mem::zeroed();
                let sz = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
                let got = libc::proc_pidinfo(
                    cur,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    &mut info as *mut _ as *mut _,
                    sz,
                );
                if got <= 0 {
                    break;
                }
                cur = info.pbi_ppid as i32;
            }
        }
    }

    /// Get the frontmost app via NSWorkspace (instant; no osascript).
    pub fn get_frontmost_app() -> Option<PreviousApp> {
        unsafe {
            log("get_frontmost_app: querying NSWorkspace");
            let workspace: id = msg_send![class!(NSWorkspace), sharedWorkspace];
            if workspace == nil {
                log("get_frontmost_app: sharedWorkspace is nil");
                return None;
            }
            let app: id = msg_send![workspace, frontmostApplication];
            if app == nil {
                log("get_frontmost_app: frontmostApplication is nil");
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            let name = nsstring_to_string(msg_send![app, localizedName])
                .unwrap_or_else(|| "unknown".into());
            let bundle: Option<String> = nsstring_to_string(msg_send![app, bundleIdentifier]);
            let active: bool = msg_send![app, isActive];
            log(format!(
                "get_frontmost_app: name={name:?} pid={pid} bundle={bundle:?} isActive={active}"
            ));
            Some(PreviousApp { pid, name })
        }
    }

    /// Best-effort: first on-screen window whose owner is not a launcher/terminal.
    /// Used when frontmost is Raycast/Terminal so we still restore the real target app.
    pub fn get_target_app_from_window_list() -> Option<PreviousApp> {
        unsafe {
            // CFArray is toll-free bridged to NSArray — use cocoa msg_send on it.
            extern "C" {
                fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> id;
                fn CFRelease(cf: id);
            }

            const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
            const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
            let opts =
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS;

            let arr: id = CGWindowListCopyWindowInfo(opts, 0);
            if arr == nil {
                log("window_list: CGWindowListCopyWindowInfo returned null");
                return None;
            }

            let len: usize = msg_send![arr, count];
            log(format!("window_list: {len} on-screen window(s)"));

            let key_owner = NSString::alloc(nil).init_str("kCGWindowOwnerName");
            let key_pid = NSString::alloc(nil).init_str("kCGWindowOwnerPID");
            let key_layer = NSString::alloc(nil).init_str("kCGWindowLayer");
            let key_name = NSString::alloc(nil).init_str("kCGWindowName");

            let mut result = None;
            for i in 0..len {
                let dict: id = msg_send![arr, objectAtIndex: i];
                if dict == nil {
                    continue;
                }

                let owner = nsstring_to_string(msg_send![dict, objectForKey: key_owner])
                    .unwrap_or_default();
                let pid_obj: id = msg_send![dict, objectForKey: key_pid];
                let pid: i32 = if pid_obj != nil {
                    msg_send![pid_obj, intValue]
                } else {
                    0
                };
                let layer_obj: id = msg_send![dict, objectForKey: key_layer];
                let layer: i64 = if layer_obj != nil {
                    msg_send![layer_obj, longLongValue]
                } else {
                    0
                };
                let wname =
                    nsstring_to_string(msg_send![dict, objectForKey: key_name]).unwrap_or_default();

                // Layer 0 = normal app windows. Skip menubar/dock/overlays.
                if layer != 0 {
                    continue;
                }
                if owner.is_empty() || pid <= 0 {
                    continue;
                }
                if is_launcher_name(&owner) {
                    log(format!(
                        "window_list: skip launcher owner={owner:?} pid={pid} title={wname:?}"
                    ));
                    continue;
                }

                log(format!(
                    "window_list: pick owner={owner:?} pid={pid} title={wname:?} layer={layer}"
                ));
                result = Some(PreviousApp { pid, name: owner });
                break;
            }

            CFRelease(arr);
            if result.is_none() {
                log("window_list: no non-launcher window found");
            }
            result
        }
    }

    /// Resolve which app to restore on quit: prefer non-launcher frontmost,
    /// else fall back to top non-launcher on-screen window.
    pub fn resolve_previous_app() -> Option<PreviousApp> {
        let front = get_frontmost_app();
        log(format!("resolve_previous_app: frontmost={front:?}"));
        if let Some(ref a) = front {
            if !is_launcher_name(&a.name) {
                log(format!(
                    "resolve_previous_app: using frontmost {} (pid {})",
                    a.name, a.pid
                ));
                return front;
            }
            log(format!(
                "resolve_previous_app: frontmost {:?} is launcher — scanning window list",
                a.name
            ));
        }
        let from_list = get_target_app_from_window_list();
        log(format!(
            "resolve_previous_app: window_list result = {from_list:?}"
        ));
        from_list
    }

    /// Activate an app by process id (instant; no osascript).
    pub fn activate_app_by_pid(pid: i32) {
        unsafe {
            log(format!("activate_app_by_pid: pid={pid}"));
            let app = NSRunningApplication::runningApplicationWithProcessIdentifier(nil, pid);
            if app == nil {
                log(format!(
                    "activate_app_by_pid: no NSRunningApplication for pid={pid}"
                ));
                return;
            }
            let name = nsstring_to_string(msg_send![app, localizedName]);
            let ok: bool = app.activateWithOptions_(NSApplicationActivateIgnoringOtherApps);
            log(format!(
                "activate_app_by_pid: name={name:?} activate returned {ok}"
            ));
        }
    }

    /// Raycast (and other script hosts) launch us as a "Non UI" background tool.
    /// Transform into a UI-element app so we can own a key window + receive input.
    pub fn prepare_app() {
        unsafe {
            // ProcessSerialNumber + TransformProcessType (ApplicationServices).
            #[repr(C)]
            struct ProcessSerialNumber {
                high: u32,
                low: u32,
            }
            extern "C" {
                fn TransformProcessType(psn: *mut ProcessSerialNumber, transform_state: u32)
                    -> i32;
                fn GetCurrentProcess(psn: *mut ProcessSerialNumber) -> i32;
            }
            // kProcessTransformToUIElementApplication = 4 (LSUIElement-like)
            // kProcessTransformToForegroundApplication = 1
            const K_PROCESS_TRANSFORM_TO_UI_ELEMENT_APPLICATION: u32 = 4;

            let mut psn = ProcessSerialNumber { high: 0, low: 0 };
            let get_err = GetCurrentProcess(&mut psn);
            let xform_err = TransformProcessType(
                &mut psn,
                K_PROCESS_TRANSFORM_TO_UI_ELEMENT_APPLICATION,
            );
            log(format!(
                "prepare_app: GetCurrentProcess={get_err} TransformProcessType(UIElement)={xform_err} psn=({} {})",
                psn.high, psn.low
            ));

            let app = NSApp();
            if app == nil {
                log("prepare_app: NSApp is nil");
                return;
            }
            // Accessory = no Dock bounce / less Space switching, still can show windows.
            let ok = app.setActivationPolicy_(NSApplicationActivationPolicyAccessory);
            log(format!(
                "prepare_app: setActivationPolicy(Accessory) returned {ok}"
            ));
            // Finish launching so window server knows we exist (important for Raycast).
            let _: () = msg_send![app, finishLaunching];
            log("prepare_app: finishLaunching");
        }
    }

    /// Force our overlay key + front. Uses both NSApp and NSRunningApplication,
    /// plus orderFrontRegardless (works even when activate is denied for CLI tools).
    pub fn force_overlay_front(window: &Window) {
        unsafe {
            let ns_window = window.ns_window() as id;
            if ns_window == nil {
                log("force_overlay_front: ns_window nil");
                return;
            }

            let app = NSApp();
            if app != nil {
                app.activateIgnoringOtherApps_(YES);
                log("force_overlay_front: NSApp.activateIgnoringOtherApps(YES)");
            }

            let cur = NSRunningApplication::currentApplication(nil);
            if cur != nil {
                let ok: bool = cur.activateWithOptions_(NSApplicationActivateIgnoringOtherApps);
                log(format!(
                    "force_overlay_front: NSRunningApplication.activate => {ok}"
                ));
            }

            // orderFrontRegardless does not require activation privileges.
            ns_window.orderFrontRegardless();
            ns_window.makeKeyAndOrderFront_(nil);
            let _: () = msg_send![ns_window, makeMainWindow];
            log("force_overlay_front: orderFrontRegardless + makeKeyAndOrderFront + makeMainWindow");

            if let Some(front) = get_frontmost_app() {
                log(format!(
                    "force_overlay_front: frontmost now = {} (pid {})",
                    front.name, front.pid
                ));
            }
            dump_window_state("force_overlay_front", ns_window);
        }
    }

    /// Configure the window as a Space-joining fullscreen overlay.
    ///
    /// Avoids `set_simple_fullscreen` (that mutates app-wide presentation
    /// options and tends to bounce you onto the launcher's Space).
    pub fn configure_overlay_window(window: &Window) {
        unsafe {
            let ns_window = window.ns_window() as id;
            log(format!(
                "configure_overlay_window: ns_window={ns_window:?} class={}",
                class_name(ns_window)
            ));
            if ns_window == nil {
                log("configure_overlay_window: ABORT ns_window is nil");
                return;
            }

            dump_window_state("configure_overlay_window: BEFORE", ns_window);

            // Compatible flags only (mutually exclusive groups!):
            // - FullScreenAuxiliary: allowed on a fullscreen Space with another app
            // - CanJoinAllSpaces: appear on every Space (no switch to "our" Space)
            // - Stationary: don't get collected/moved by Exposé/Space changes
            // - IgnoresCycle: skip Cmd-Tab
            // Do NOT combine CanJoinAllSpaces with MoveToActiveSpace.
            // Do NOT combine Stationary with Transient/Managed.
            let behavior = NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorStationary
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorIgnoresCycle;
            log(format!(
                "configure_overlay_window: collectionBehavior=0x{:x} \
                 (FullScreenAuxiliary|CanJoinAllSpaces|Stationary|IgnoresCycle)",
                behavior.bits()
            ));
            ns_window.setCollectionBehavior_(behavior);

            // Above normal content. NSScreenSaverWindowLevel == 1000; status == 25.
            // Use 100 (just under screensaver) so we cover fullscreen apps reliably.
            const OVERLAY_LEVEL: NSInteger = 100;
            log(format!(
                "configure_overlay_window: setLevel({OVERLAY_LEVEL})"
            ));
            ns_window.setLevel_(OVERLAY_LEVEL);
            ns_window.setHidesOnDeactivate_(NO);
            ns_window.setAlphaValue_(1.0);
            let _: () = msg_send![ns_window, setOpaque: YES];
            let _: () = msg_send![ns_window, setHasShadow: NO];

            // Cover the screen the window is on (no simple_fullscreen side effects).
            let screen: id = msg_send![ns_window, screen];
            let screen = if screen == nil {
                let screens: id = msg_send![class!(NSScreen), screens];
                let main: id = msg_send![screens, objectAtIndex: 0usize];
                main
            } else {
                screen
            };
            if screen != nil {
                let frame: cocoa::foundation::NSRect = msg_send![screen, frame];
                log(format!(
                    "configure_overlay_window: setFrame screen ({:.0},{:.0} {:.0}x{:.0})",
                    frame.origin.x, frame.origin.y, frame.size.width, frame.size.height
                ));
                let _: () = msg_send![ns_window, setFrame: frame display: YES];
            }

            dump_window_state("configure_overlay_window: AFTER", ns_window);
        }
    }

    pub fn dump_winit_window(label: &str, window: &Window) {
        unsafe {
            let ns_window = window.ns_window() as id;
            dump_window_state(label, ns_window);
        }
        let size = window.inner_size();
        let outer = window.outer_size();
        let pos = window.outer_position().ok();
        let focused = window.has_focus();
        let visible = window.is_visible();
        log(format!(
            "{label}: winit inner={}x{} outer={}x{} pos={pos:?} focused={focused} visible={visible:?}",
            size.width, size.height, outer.width, outer.height
        ));
    }
}

struct ViewState {
    zoom: f32,
    offset_x: f32,
    offset_y: f32,
    drag_start: Option<(f32, f32)>,
    last_cursor_pos: (f32, f32),
}

impl ViewState {
    fn new() -> Self {
        Self {
            zoom: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            drag_start: None,
            last_cursor_pos: (0.0, 0.0),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    log_init();
    log("main: start");

    #[cfg(target_os = "macos")]
    macos::log_process_context();

    // Capture FIRST, before any NSApp/window work that could switch Spaces.
    // Resolve restore target without treating Raycast/Terminal as the target.
    #[cfg(target_os = "macos")]
    let previous_app = {
        let app = macos::resolve_previous_app();
        log(format!("main: previous_app for restore = {app:?}"));
        app
    };

    #[cfg(not(target_os = "macos"))]
    #[allow(unused_variables)]
    let previous_app: Option<()> = None;

    log("main: listing screens");
    let screens = Screen::all()?;
    log(format!("main: found {} screen(s)", screens.len()));
    for (i, s) in screens.iter().enumerate() {
        let d = &s.display_info;
        log(format!(
            "main: screen[{i}] id={} {}x{} scale={:.2} origin=({},{}) primary={}",
            d.id, d.width, d.height, d.scale_factor, d.x, d.y, d.is_primary
        ));
    }
    let screen = screens.first().ok_or("No screens found")?;
    log("main: capturing primary screen…");
    let capture_start = Instant::now();
    let img_buffer = screen.capture()?;
    log(format!(
        "main: capture done in {:?} — {}x{} ({} bytes)",
        capture_start.elapsed(),
        img_buffer.width(),
        img_buffer.height(),
        img_buffer.as_raw().len()
    ));

    log("main: creating EventLoop");
    let event_loop = EventLoop::new();
    log("main: EventLoop created");

    #[cfg(target_os = "macos")]
    {
        log("main: prepare_app (Accessory activation policy)");
        macos::prepare_app();
    }

    log("main: building window (decorations=false, visible=false)");
    let window = WindowBuilder::new()
        .with_title("Moomer")
        .with_decorations(false)
        .with_visible(false)
        .with_position(PhysicalPosition::new(0, 0))
        .build(&event_loop)?;
    log("main: window built");

    #[cfg(target_os = "macos")]
    {
        // Overlay config BEFORE showing — join all Spaces, high level, cover screen.
        // Intentionally NOT using set_simple_fullscreen (it changes app presentation
        // options and bounces focus/Space to the launcher).
        log("main: configure_overlay_window");
        macos::configure_overlay_window(&window);
        macos::dump_winit_window("main: after configure", &window);

        log("main: set_visible(true)");
        window.set_visible(true);

        log("main: force_overlay_front");
        macos::force_overlay_front(&window);

        // Re-apply after show (winit can clobber level/behavior).
        log("main: re-configure + re-front after show");
        macos::configure_overlay_window(&window);
        macos::force_overlay_front(&window);
        macos::dump_winit_window("main: final window state", &window);
    }

    #[cfg(not(target_os = "macos"))]
    {
        window.set_visible(true);
        window.focus_window();
    }

    let window_size = window.inner_size();
    let mut surface_width = window_size.width.max(1);
    let mut surface_height = window_size.height.max(1);
    log(format!(
        "main: creating Pixels surface {surface_width}x{surface_height}"
    ));
    let surface_texture = SurfaceTexture::new(surface_width, surface_height, &window);
    let pixels_start = Instant::now();
    let mut pixels = Pixels::new(surface_width, surface_height, surface_texture)?;
    log(format!(
        "main: Pixels ready in {:?}",
        pixels_start.elapsed()
    ));

    let mut view_state = ViewState::new();
    let mut redraw_count: u32 = 0;
    let mut logged_first_redraw = false;
    // Raycast (and friends) often re-activate themselves right after spawning us.
    // For a short window, steal focus back.
    let focus_guard_until = Instant::now() + std::time::Duration::from_millis(1500);
    let mut focus_reclaims: u32 = 0;

    window.request_redraw();
    log("main: entering event loop (press q to quit)");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(cause) => {
                use winit::event::StartCause;
                if matches!(cause, StartCause::Init) {
                    log(format!("event: NewEvents({cause:?})"));
                    #[cfg(target_os = "macos")]
                    {
                        log("event: Init — force_overlay_front");
                        macos::force_overlay_front(&window);
                    }
                }
            }
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    log("event: CloseRequested");
                    #[cfg(target_os = "macos")]
                    if let Some(ref app) = previous_app {
                        log(format!(
                            "event: restoring previous app {} (pid {})",
                            app.name, app.pid
                        ));
                        macos::activate_app_by_pid(app.pid);
                    } else {
                        log("event: no previous_app to restore");
                    }
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::Focused(focused) => {
                    log(format!("event: Focused({focused})"));
                    #[cfg(target_os = "macos")]
                    {
                        macos::dump_winit_window("event: Focused dump", &window);
                        if !focused && Instant::now() < focus_guard_until && focus_reclaims < 8 {
                            focus_reclaims += 1;
                            log(format!(
                                "event: lost focus during guard window — reclaim #{focus_reclaims}"
                            ));
                            macos::force_overlay_front(&window);
                        }
                    }
                }
                WindowEvent::Occluded(occluded) => {
                    log(format!("event: Occluded({occluded})"));
                }
                WindowEvent::Resized(new_size) => {
                    log(format!(
                        "event: Resized {}x{} (scale_factor={:?})",
                        new_size.width,
                        new_size.height,
                        window.scale_factor()
                    ));
                    if new_size.width > 0 && new_size.height > 0 {
                        surface_width = new_size.width;
                        surface_height = new_size.height;
                        match pixels.resize_surface(surface_width, surface_height) {
                            Ok(()) => log("event: resize_surface ok"),
                            Err(e) => log(format!("event: resize_surface ERR {e}")),
                        }
                        match pixels.resize_buffer(surface_width, surface_height) {
                            Ok(()) => log("event: resize_buffer ok"),
                            Err(e) => log(format!("event: resize_buffer ERR {e}")),
                        }
                        window.request_redraw();
                    } else {
                        log("event: Resized ignored (zero dimension)");
                    }
                }
                WindowEvent::Moved(pos) => {
                    log(format!("event: Moved ({}, {})", pos.x, pos.y));
                }
                WindowEvent::CursorMoved { position, .. } => {
                    view_state.last_cursor_pos = (position.x as f32, position.y as f32);

                    if let Some((start_x, start_y)) = view_state.drag_start {
                        let dx = position.x as f32 - start_x;
                        let dy = position.y as f32 - start_y;
                        view_state.offset_x += dx;
                        view_state.offset_y += dy;
                        view_state.drag_start = Some((position.x as f32, position.y as f32));
                        window.request_redraw();
                    }
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    log(format!("event: MouseInput {button:?} {state:?}"));
                    match state {
                        ElementState::Pressed => {
                            if button == winit::event::MouseButton::Left {
                                view_state.drag_start = Some(view_state.last_cursor_pos);
                            }
                        }
                        ElementState::Released => {
                            view_state.drag_start = None;
                        }
                    }
                }
                WindowEvent::MouseWheel { delta, phase, .. } => {
                    if phase == TouchPhase::Moved || phase == TouchPhase::Started {
                        match delta {
                            MouseScrollDelta::LineDelta(_, y) => {
                                apply_zoom(&mut view_state, 1.0 + (y * 0.1));
                                window.request_redraw();
                            }
                            MouseScrollDelta::PixelDelta(pos) => {
                                let zoom_delta = pos.y as f32;
                                if zoom_delta.abs() > 0.1 {
                                    apply_zoom(&mut view_state, 1.0 + (zoom_delta * 0.005));
                                }
                                window.request_redraw();
                            }
                        }
                    }
                }
                WindowEvent::KeyboardInput { input, .. } => {
                    if input.state == ElementState::Pressed {
                        log(format!(
                            "event: KeyPressed virtual={:?} scancode={}",
                            input.virtual_keycode, input.scancode
                        ));
                        if let Some(VirtualKeyCode::Q) = input.virtual_keycode {
                            log("event: quit key (q)");
                            #[cfg(target_os = "macos")]
                            if let Some(ref app) = previous_app {
                                log(format!(
                                    "event: restoring previous app {} (pid {})",
                                    app.name, app.pid
                                ));
                                macos::activate_app_by_pid(app.pid);
                            } else {
                                log("event: no previous_app to restore");
                            }
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                }
                WindowEvent::ScaleFactorChanged {
                    scale_factor,
                    new_inner_size,
                } => {
                    log(format!(
                        "event: ScaleFactorChanged scale={scale_factor} new_inner={}x{}",
                        new_inner_size.width, new_inner_size.height
                    ));
                }
                WindowEvent::ModifiersChanged(_)
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::AxisMotion { .. }
                | WindowEvent::Touch(_)
                | WindowEvent::ReceivedCharacter(_) => {}
                other => {
                    log(format!("event: WindowEvent::{other:?}"));
                }
            },
            Event::RedrawRequested(_) => {
                redraw_count += 1;
                if !logged_first_redraw {
                    log(format!(
                        "event: first RedrawRequested — buffer {surface_width}x{surface_height}, zoom={}",
                        view_state.zoom
                    ));
                    #[cfg(target_os = "macos")]
                    macos::dump_winit_window("event: first redraw window", &window);
                    logged_first_redraw = true;
                } else if redraw_count <= 3 || redraw_count % 120 == 0 {
                    log(format!(
                        "event: RedrawRequested #{redraw_count} zoom={:.3} offset=({:.1},{:.1})",
                        view_state.zoom, view_state.offset_x, view_state.offset_y
                    ));
                }
                let t0 = Instant::now();
                render(
                    pixels.frame_mut(),
                    &img_buffer,
                    &view_state,
                    surface_width,
                    surface_height,
                );
                let render_cpu = t0.elapsed();
                match pixels.render() {
                    Ok(()) => {
                        if redraw_count <= 2 {
                            log(format!(
                                "event: pixels.render ok (cpu fill {render_cpu:?})"
                            ));
                        }
                    }
                    Err(e) => {
                        log(format!("event: pixels.render ERR {e} — exiting"));
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::LoopDestroyed => {
                log("event: LoopDestroyed — bye");
            }
            Event::MainEventsCleared | Event::RedrawEventsCleared | Event::DeviceEvent { .. } => {}
            other => {
                log(format!("event: {other:?}"));
            }
        }
    });
}

fn apply_zoom(view_state: &mut ViewState, zoom_factor: f32) {
    let new_zoom = (view_state.zoom * zoom_factor).max(0.1).min(10.0);
    let cursor_x = view_state.last_cursor_pos.0;
    let cursor_y = view_state.last_cursor_pos.1;
    let actual_zoom_factor = new_zoom / view_state.zoom;
    view_state.zoom = new_zoom;
    view_state.offset_x = cursor_x - (cursor_x - view_state.offset_x) * actual_zoom_factor;
    view_state.offset_y = cursor_y - (cursor_y - view_state.offset_y) * actual_zoom_factor;
}

fn render(
    frame: &mut [u8],
    screenshot: &image::RgbaImage,
    view_state: &ViewState,
    window_width: u32,
    window_height: u32,
) {
    for pixel in frame.chunks_exact_mut(4) {
        pixel[0] = 0;
        pixel[1] = 0;
        pixel[2] = 0;
        pixel[3] = 255;
    }

    let screenshot_width = screenshot.width();
    let screenshot_height = screenshot.height();

    for y in 0..window_height {
        for x in 0..window_width {
            let src_x_f = (x as f32 - view_state.offset_x) / view_state.zoom;
            let src_y_f = (y as f32 - view_state.offset_y) / view_state.zoom;

            if src_x_f >= 0.0 && src_y_f >= 0.0 {
                let src_x = src_x_f as u32;
                let src_y = src_y_f as u32;

                if src_x < screenshot_width && src_y < screenshot_height {
                    let pixel = screenshot.get_pixel(src_x, src_y);
                    let offset = (y * window_width + x) as usize * 4;

                    if offset + 3 < frame.len() {
                        frame[offset] = pixel[0];
                        frame[offset + 1] = pixel[1];
                        frame[offset + 2] = pixel[2];
                        frame[offset + 3] = pixel[3];
                    }
                }
            }
        }
    }
}
