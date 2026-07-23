use pixels::{Pixels, SurfaceTexture};
use screenshots::Screen;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{ElementState, Event, MouseScrollDelta, TouchPhase, VirtualKeyCode, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::{Window, WindowBuilder, WindowId},
};
#[cfg(target_os = "macos")]
use winit::platform::macos::MonitorHandleExtMacOS;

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
    ///
    /// `preferred_ns_screen` — when set (from `MonitorHandleExtMacOS::ns_screen`),
    /// the overlay is forced onto that display. Essential for multi-monitor.
    pub fn configure_overlay_window(window: &Window, preferred_ns_screen: Option<*mut std::ffi::c_void>) {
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

            // Prefer the explicit NSScreen for this monitor; fall back to geometry match.
            let screen: id = match preferred_ns_screen {
                Some(ptr) if !ptr.is_null() => ptr as id,
                _ => screen_for_window(ns_window),
            };
            if screen != nil {
                let frame: cocoa::foundation::NSRect = msg_send![screen, frame];
                log(format!(
                    "configure_overlay_window: setFrame screen ({:.0},{:.0} {:.0}x{:.0}) preferred={}",
                    frame.origin.x,
                    frame.origin.y,
                    frame.size.width,
                    frame.size.height,
                    preferred_ns_screen.is_some()
                ));
                let _: () = msg_send![ns_window, setFrame: frame display: YES];
            } else {
                log("configure_overlay_window: WARNING no NSScreen matched");
            }

            dump_window_state("configure_overlay_window: AFTER", ns_window);
        }
    }

    /// Pick the NSScreen that contains the window center; fall back to deepest screen match
    /// by frame intersection, then main screen. Critical for multi-monitor overlays.
    unsafe fn screen_for_window(ns_window: id) -> id {
        let screens: id = msg_send![class!(NSScreen), screens];
        if screens == nil {
            return nil;
        }
        let count: usize = msg_send![screens, count];
        if count == 0 {
            return nil;
        }

        let win_frame: cocoa::foundation::NSRect = msg_send![ns_window, frame];
        let cx = win_frame.origin.x + win_frame.size.width / 2.0;
        let cy = win_frame.origin.y + win_frame.size.height / 2.0;

        // Prefer screen whose frame contains the window center.
        for i in 0..count {
            let s: id = msg_send![screens, objectAtIndex: i];
            let f: cocoa::foundation::NSRect = msg_send![s, frame];
            if cx >= f.origin.x
                && cy >= f.origin.y
                && cx < f.origin.x + f.size.width
                && cy < f.origin.y + f.size.height
            {
                return s;
            }
        }

        // Next: largest intersection area with window frame.
        let mut best: id = nil;
        let mut best_area = -1.0f64;
        for i in 0..count {
            let s: id = msg_send![screens, objectAtIndex: i];
            let f: cocoa::foundation::NSRect = msg_send![s, frame];
            let x0 = win_frame.origin.x.max(f.origin.x);
            let y0 = win_frame.origin.y.max(f.origin.y);
            let x1 = (win_frame.origin.x + win_frame.size.width).min(f.origin.x + f.size.width);
            let y1 = (win_frame.origin.y + win_frame.size.height).min(f.origin.y + f.size.height);
            let area = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
            if area > best_area {
                best_area = area;
                best = s;
            }
        }
        if best != nil && best_area > 0.0 {
            return best;
        }

        // Last resort: main screen (index 0 is not always main; use NSScreen.mainScreen).
        let main: id = msg_send![class!(NSScreen), mainScreen];
        if main != nil {
            main
        } else {
            msg_send![screens, objectAtIndex: 0usize]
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

    /// Global mouse position in AppKit/CG display coordinates (points; origin bottom-left of main).
    pub fn cursor_screen_point() -> (i32, i32) {
        unsafe {
            let pt: cocoa::foundation::NSPoint = msg_send![class!(NSEvent), mouseLocation];
            let x = pt.x.round() as i32;
            let y = pt.y.round() as i32;
            log(format!("cursor_screen_point: ({x}, {y})"));
            (x, y)
        }
    }

    /// CGDirectDisplayID of the NSScreen that currently contains the mouse cursor.
    /// Prefer this over coordinate→display guesses; frame hit-test is authoritative.
    pub fn display_id_under_cursor() -> Option<u32> {
        unsafe {
            let pt: cocoa::foundation::NSPoint = msg_send![class!(NSEvent), mouseLocation];
            log(format!(
                "display_id_under_cursor: mouseLocation=({:.1}, {:.1})",
                pt.x, pt.y
            ));

            let screens: id = msg_send![class!(NSScreen), screens];
            if screens == nil {
                return None;
            }
            let count: usize = msg_send![screens, count];
            let key = NSString::alloc(nil).init_str("NSScreenNumber");

            for i in 0..count {
                let s: id = msg_send![screens, objectAtIndex: i];
                let f: cocoa::foundation::NSRect = msg_send![s, frame];
                let inside = pt.x >= f.origin.x
                    && pt.y >= f.origin.y
                    && pt.x < f.origin.x + f.size.width
                    && pt.y < f.origin.y + f.size.height;
                let desc: id = msg_send![s, deviceDescription];
                let num_obj: id = if desc != nil {
                    msg_send![desc, objectForKey: key]
                } else {
                    nil
                };
                let display_id: u32 = if num_obj != nil {
                    let v: u64 = msg_send![num_obj, unsignedLongLongValue];
                    v as u32
                } else {
                    0
                };
                log(format!(
                    "display_id_under_cursor: screen[{i}] id={display_id} frame=({:.0},{:.0} {:.0}x{:.0}) contains_cursor={inside}",
                    f.origin.x, f.origin.y, f.size.width, f.size.height
                ));
                if inside && display_id != 0 {
                    log(format!(
                        "display_id_under_cursor: picked display_id={display_id}"
                    ));
                    return Some(display_id);
                }
            }
            log("display_id_under_cursor: no NSScreen contains cursor");
            None
        }
    }

    /// NSScreen* for a CGDirectDisplayID (for setFrame on the correct monitor).
    pub fn ns_screen_for_display_id(display_id: u32) -> Option<*mut std::ffi::c_void> {
        unsafe {
            let screens: id = msg_send![class!(NSScreen), screens];
            if screens == nil {
                return None;
            }
            let count: usize = msg_send![screens, count];
            let key = NSString::alloc(nil).init_str("NSScreenNumber");
            for i in 0..count {
                let s: id = msg_send![screens, objectAtIndex: i];
                let desc: id = msg_send![s, deviceDescription];
                if desc == nil {
                    continue;
                }
                let num_obj: id = msg_send![desc, objectForKey: key];
                if num_obj == nil {
                    continue;
                }
                let v: u64 = msg_send![num_obj, unsignedLongLongValue];
                if v as u32 == display_id {
                    log(format!(
                        "ns_screen_for_display_id: found display_id={display_id} at index {i}"
                    ));
                    return Some(s as *mut std::ffi::c_void);
                }
            }
            log(format!(
                "ns_screen_for_display_id: no NSScreen for display_id={display_id}"
            ));
            None
        }
    }
}

struct ViewState {
    zoom: f32,
    offset_x: f32,
    offset_y: f32,
    drag_start: Option<(f32, f32)>,
    /// Cursor in the window that last saw pointer motion (physical pixels).
    last_cursor_pos: (f32, f32),
    /// Window that owns `last_cursor_pos` / active drag.
    active_window: Option<WindowId>,
}

impl ViewState {
    fn new() -> Self {
        Self {
            zoom: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            drag_start: None,
            last_cursor_pos: (0.0, 0.0),
            active_window: None,
        }
    }
}

/// One fullscreen overlay: screenshot + window + GPU surface for a single display.
struct Overlay {
    window: Window,
    pixels: Pixels,
    surface_width: u32,
    surface_height: u32,
    screenshot: image::RgbaImage,
    is_primary: bool,
    display_id: u32,
}

impl Overlay {
    fn id(&self) -> WindowId {
        self.window.id()
    }
}

struct CapturedDisplay {
    image: image::RgbaImage,
    id: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_factor: f32,
    is_primary: bool,
}

fn physical_dims(cap: &CapturedDisplay) -> (u32, u32) {
    // Prefer actual capture size (physical pixels); fall back to logical * scale.
    let w = cap.image.width();
    let h = cap.image.height();
    if w > 0 && h > 0 {
        (w, h)
    } else {
        (
            (cap.width as f32 * cap.scale_factor).round() as u32,
            (cap.height as f32 * cap.scale_factor).round() as u32,
        )
    }
}

/// Match a winit monitor to a captured display.
/// On macOS, require exact CGDirectDisplayID match — fuzzy size matching is dangerous
/// when only one capture exists (it would glue an external capture onto the laptop).
fn match_capture_for_monitor(
    monitor: &winit::monitor::MonitorHandle,
    captures: &[CapturedDisplay],
    used: &[bool],
) -> Option<usize> {
    #[cfg(target_os = "macos")]
    {
        let native = monitor.native_id();
        return captures
            .iter()
            .enumerate()
            .find(|(i, c)| !used[*i] && c.id == native)
            .map(|(i, _)| i);
    }

    #[cfg(not(target_os = "macos"))]
    {
        // Fallback: physical size + origin (non-macOS only).
        let msize = monitor.size();
        let mpos = monitor.position();
        let scale = monitor.scale_factor();
        let mon_logical_w = (msize.width as f64 / scale).round() as i64;
        let mon_logical_h = (msize.height as f64 / scale).round() as i64;

        let mut best: Option<(usize, i64)> = None;
        for (i, cap) in captures.iter().enumerate() {
            if used[i] {
                continue;
            }
            let (pw, ph) = physical_dims(cap);
            let dw = (pw as i64 - msize.width as i64).abs();
            let dh = (ph as i64 - msize.height as i64).abs();
            let dlw = (cap.width as i64 - mon_logical_w).abs();
            let dlh = (cap.height as i64 - mon_logical_h).abs();
            let expected_x = (cap.x as f64 * cap.scale_factor as f64).round() as i64;
            let expected_y = (cap.y as f64 * cap.scale_factor as f64).round() as i64;
            let dpos = (expected_x - mpos.x as i64).abs() + (expected_y - mpos.y as i64).abs();
            let score = (dw + dh).min(dlw + dlh) * 1000 + dpos;
            // Reject clearly wrong matches (e.g. 2560 capture onto 1512 monitor).
            if score > 200_000 {
                continue;
            }
            if best.map(|(_, s)| score < s).unwrap_or(true) {
                best = Some((i, score));
            }
        }
        best.map(|(i, _)| i)
    }
}

fn request_redraw_all(overlays: &[Overlay]) {
    for o in overlays {
        o.window.request_redraw();
    }
}

fn force_all_front(overlays: &[Overlay]) {
    #[cfg(target_os = "macos")]
    {
        // Key the primary (or first) window; orderFront all so every display is covered.
        for o in overlays {
            macos::force_overlay_front(&o.window);
        }
        if let Some(primary) = overlays.iter().find(|o| o.is_primary).or_else(|| overlays.first())
        {
            macos::force_overlay_front(&primary.window);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        for o in overlays {
            o.window.focus_window();
        }
    }
}

fn restore_and_exit(
    previous_app: &Option<macos_previous::PreviousApp>,
    control_flow: &mut ControlFlow,
) {
    #[cfg(target_os = "macos")]
    if let Some(app) = previous_app {
        log(format!(
            "event: restoring previous app {} (pid {})",
            app.name, app.pid
        ));
        macos::activate_app_by_pid(app.pid);
    } else {
        log("event: no previous_app to restore");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = previous_app;
    *control_flow = ControlFlow::Exit;
}

// Thin alias so restore_and_exit can mention PreviousApp on non-mac stubs.
#[cfg(target_os = "macos")]
mod macos_previous {
    pub use super::macos::PreviousApp;
}

#[cfg(not(target_os = "macos"))]
mod macos_previous {
    #[derive(Clone, Debug)]
    pub struct PreviousApp {
        pub pid: i32,
        pub name: String,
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
    let previous_app: Option<macos_previous::PreviousApp> = None;

    log("main: listing screens");
    let screens = Screen::all()?;
    log(format!("main: found {} screen(s)", screens.len()));
    if screens.is_empty() {
        return Err("No screens found".into());
    }
    for (i, s) in screens.iter().enumerate() {
        let d = &s.display_info;
        log(format!(
            "main: screen[{i}] id={} {}x{} scale={:.2} origin=({},{}) primary={}",
            d.id, d.width, d.height, d.scale_factor, d.x, d.y, d.is_primary
        ));
    }

    // Only zoom the display under the cursor (falls back to primary).
    let target_screen = {
        #[cfg(target_os = "macos")]
        {
            let by_id = macos::display_id_under_cursor().and_then(|id| {
                screens
                    .iter()
                    .find(|s| s.display_info.id == id)
                    .copied()
            });
            if let Some(s) = by_id {
                log(format!(
                    "main: target display under cursor = id={} primary={} {}x{} @ ({},{})",
                    s.display_info.id,
                    s.display_info.is_primary,
                    s.display_info.width,
                    s.display_info.height,
                    s.display_info.x,
                    s.display_info.y
                ));
                s
            } else {
                // Fallback: CG point lookup (same coord space as NSEvent.mouseLocation).
                let (cx, cy) = macos::cursor_screen_point();
                match Screen::from_point(cx, cy) {
                    Ok(s) => {
                        log(format!(
                            "main: target via from_point = id={} primary={}",
                            s.display_info.id, s.display_info.is_primary
                        ));
                        s
                    }
                    Err(e) => {
                        log(format!(
                            "main: cursor display lookup failed ({e}) — using primary/first"
                        ));
                        screens
                            .iter()
                            .find(|s| s.display_info.is_primary)
                            .copied()
                            .or_else(|| screens.first().copied())
                            .ok_or("No screens found")?
                    }
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            screens
                .iter()
                .find(|s| s.display_info.is_primary)
                .copied()
                .or_else(|| screens.first().copied())
                .ok_or("No screens found")?
        }
    };
    let target_display_id = target_screen.display_info.id;

    log(format!(
        "main: capturing target screen id={} only…",
        target_screen.display_info.id
    ));
    let capture_start = Instant::now();
    let d = &target_screen.display_info;
    let image = target_screen.capture()?;
    log(format!(
        "main: capture id={} done in {:?} — {}x{} ({} bytes) primary={}",
        d.id,
        capture_start.elapsed(),
        image.width(),
        image.height(),
        image.as_raw().len(),
        d.is_primary
    ));
    let mut captures = vec![CapturedDisplay {
        image,
        id: d.id,
        x: d.x,
        y: d.y,
        width: d.width,
        height: d.height,
        scale_factor: d.scale_factor,
        is_primary: d.is_primary,
    }];

    log("main: creating EventLoop");
    let event_loop = EventLoop::new();
    log("main: EventLoop created");

    #[cfg(target_os = "macos")]
    {
        log("main: prepare_app (Accessory activation policy)");
        macos::prepare_app();
    }

    let monitors: Vec<_> = event_loop.available_monitors().collect();
    log(format!("main: winit reports {} monitor(s)", monitors.len()));
    for (i, m) in monitors.iter().enumerate() {
        let pos = m.position();
        let size = m.size();
        log(format!(
            "main: monitor[{i}] name={:?} pos=({},{}) size={}x{} scale={:.2}",
            m.name(),
            pos.x,
            pos.y,
            size.width,
            size.height,
            m.scale_factor()
        ));
    }

    // Place the (single) capture on the winit monitor with the same display id.
    // Never fuzzy-match onto another monitor — that put external captures on the laptop.
    let mut used_captures = vec![false; captures.len()];
    // (pos, size, capture, optional NSScreen* for macOS frame placement)
    let mut pairs: Vec<(
        PhysicalPosition<i32>,
        PhysicalSize<u32>,
        CapturedDisplay,
        Option<*mut std::ffi::c_void>,
    )> = Vec::new();

    fn take_capture(captures: &mut [CapturedDisplay], idx: usize) -> CapturedDisplay {
        std::mem::replace(
            &mut captures[idx],
            CapturedDisplay {
                image: image::RgbaImage::new(1, 1),
                id: 0,
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                scale_factor: 1.0,
                is_primary: false,
            },
        )
    }

    // Authoritative NSScreen for the target display (do not trust mismatched winit handles).
    #[cfg(target_os = "macos")]
    let target_ns_screen = macos::ns_screen_for_display_id(target_display_id);
    #[cfg(not(target_os = "macos"))]
    let target_ns_screen: Option<*mut std::ffi::c_void> = None;

    // Prefer the winit monitor whose native_id == target display id.
    #[cfg(target_os = "macos")]
    let matched_monitor = monitors.iter().find(|m| m.native_id() == target_display_id);
    #[cfg(not(target_os = "macos"))]
    let matched_monitor = monitors.iter().find(|m| {
        let mut used = used_captures.clone();
        match_capture_for_monitor(m, &captures, &used).is_some()
    });

    if let Some(m) = matched_monitor {
        if let Some(ci) = match_capture_for_monitor(m, &captures, &used_captures) {
            used_captures[ci] = true;
            let cap = take_capture(&mut captures, ci);
            #[cfg(target_os = "macos")]
            let ns_screen = target_ns_screen.or_else(|| m.ns_screen());
            #[cfg(not(target_os = "macos"))]
            let ns_screen: Option<*mut std::ffi::c_void> = None;
            log(format!(
                "main: paired capture id={} ({}x{} primary={}) → monitor native/pos=({},{}) size={}x{} ns_screen={:?}",
                cap.id,
                cap.image.width(),
                cap.image.height(),
                cap.is_primary,
                m.position().x,
                m.position().y,
                m.size().width,
                m.size().height,
                ns_screen
            ));
            pairs.push((m.position(), m.size(), cap, ns_screen));
        }
    } else {
        log(format!(
            "main: WARNING no winit monitor with native_id={target_display_id}"
        ));
    }

    // If still unpaired: place using capture geometry + authoritative NSScreen.
    for (i, cap) in captures.into_iter().enumerate() {
        if used_captures[i] {
            continue;
        }
        let (pw, ph) = physical_dims(&cap);
        let pos = PhysicalPosition::new(
            (cap.x as f64 * cap.scale_factor as f64).round() as i32,
            (cap.y as f64 * cap.scale_factor as f64).round() as i32,
        );
        let size = PhysicalSize::new(pw.max(1), ph.max(1));
        log(format!(
            "main: capture id={} unpaired — placing at ({},{}) size={}x{} with target NSScreen",
            cap.id, pos.x, pos.y, size.width, size.height
        ));
        pairs.push((pos, size, cap, target_ns_screen));
    }

    if pairs.is_empty() {
        return Err("No displays to overlay".into());
    }

    log(format!("main: building {} overlay window(s)", pairs.len()));
    let mut overlays: Vec<Overlay> = Vec::with_capacity(pairs.len());
    // Keep preferred NSScreen per overlay for re-configure after show.
    let mut overlay_screens: Vec<Option<*mut std::ffi::c_void>> = Vec::with_capacity(pairs.len());

    for (i, (pos, mon_size, cap, ns_screen)) in pairs.into_iter().enumerate() {
        let (pw, ph) = physical_dims(&cap);
        log(format!(
            "main: overlay[{i}] display_id={} primary={} capture={}x{} pos=({},{}) size={}x{}",
            cap.id,
            cap.is_primary,
            pw,
            ph,
            pos.x,
            pos.y,
            mon_size.width,
            mon_size.height
        ));

        let window = WindowBuilder::new()
            .with_title(if cap.is_primary {
                "Moomer".into()
            } else {
                format!("Moomer ({})", cap.id)
            })
            .with_decorations(false)
            .with_visible(false)
            .with_position(pos)
            .with_inner_size(PhysicalSize::new(
                mon_size.width.max(1),
                mon_size.height.max(1),
            ))
            .build(&event_loop)?;

        #[cfg(target_os = "macos")]
        {
            log(format!("main: configure_overlay_window[{i}]"));
            macos::configure_overlay_window(&window, ns_screen);
            macos::dump_winit_window(&format!("main: after configure[{i}]"), &window);
        }

        let window_size = window.inner_size();
        let surface_width = window_size.width.max(1);
        let surface_height = window_size.height.max(1);
        log(format!(
            "main: creating Pixels[{i}] surface {surface_width}x{surface_height}"
        ));
        let surface_texture = SurfaceTexture::new(surface_width, surface_height, &window);
        let pixels = Pixels::new(surface_width, surface_height, surface_texture)?;

        overlays.push(Overlay {
            window,
            pixels,
            surface_width,
            surface_height,
            screenshot: cap.image,
            is_primary: cap.is_primary,
            display_id: cap.id,
        });
        overlay_screens.push(ns_screen);
    }

    // Show + front all overlays.
    #[cfg(target_os = "macos")]
    {
        for (i, o) in overlays.iter().enumerate() {
            log(format!("main: set_visible(true) overlay[{i}] id={}", o.display_id));
            o.window.set_visible(true);
        }
        log("main: force_overlay_front all");
        force_all_front(&overlays);
        // Re-apply after show (winit can clobber level/behavior/frame).
        for (i, o) in overlays.iter().enumerate() {
            log(format!("main: re-configure overlay[{i}]"));
            macos::configure_overlay_window(&o.window, overlay_screens[i]);
        }
        force_all_front(&overlays);
        for (i, o) in overlays.iter().enumerate() {
            macos::dump_winit_window(&format!("main: final overlay[{i}]"), &o.window);
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        for o in &overlays {
            o.window.set_visible(true);
            o.window.focus_window();
        }
    }

    let mut view_state = ViewState::new();
    let mut redraw_count: u32 = 0;
    let mut logged_first_redraw: HashMap<WindowId, bool> = HashMap::new();
    // Raycast (and friends) often re-activate themselves right after spawning us.
    let focus_guard_until = Instant::now() + std::time::Duration::from_millis(1500);
    let mut focus_reclaims: u32 = 0;

    request_redraw_all(&overlays);
    log(format!(
        "main: entering event loop with {} overlay(s) (press q to quit)",
        overlays.len()
    ));

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(cause) => {
                use winit::event::StartCause;
                if matches!(cause, StartCause::Init) {
                    log(format!("event: NewEvents({cause:?})"));
                    log("event: Init — force all overlays front");
                    force_all_front(&overlays);
                }
            }
            Event::WindowEvent { window_id, event } => {
                let Some(idx) = overlays.iter().position(|o| o.id() == window_id) else {
                    return;
                };

                match event {
                    WindowEvent::CloseRequested => {
                        log(format!(
                            "event: CloseRequested on display_id={}",
                            overlays[idx].display_id
                        ));
                        restore_and_exit(&previous_app, control_flow);
                    }
                    WindowEvent::Focused(focused) => {
                        log(format!(
                            "event: Focused({focused}) display_id={}",
                            overlays[idx].display_id
                        ));
                        #[cfg(target_os = "macos")]
                        {
                            macos::dump_winit_window(
                                "event: Focused dump",
                                &overlays[idx].window,
                            );
                            if !focused
                                && Instant::now() < focus_guard_until
                                && focus_reclaims < 8
                            {
                                focus_reclaims += 1;
                                log(format!(
                                    "event: lost focus during guard window — reclaim #{focus_reclaims}"
                                ));
                                force_all_front(&overlays);
                            }
                        }
                    }
                    WindowEvent::Occluded(occluded) => {
                        log(format!(
                            "event: Occluded({occluded}) display_id={}",
                            overlays[idx].display_id
                        ));
                    }
                    WindowEvent::Resized(new_size) => {
                        log(format!(
                            "event: Resized {}x{} display_id={} scale_factor={:?}",
                            new_size.width,
                            new_size.height,
                            overlays[idx].display_id,
                            overlays[idx].window.scale_factor()
                        ));
                        if new_size.width > 0 && new_size.height > 0 {
                            let o = &mut overlays[idx];
                            o.surface_width = new_size.width;
                            o.surface_height = new_size.height;
                            match o.pixels.resize_surface(o.surface_width, o.surface_height) {
                                Ok(()) => log("event: resize_surface ok"),
                                Err(e) => log(format!("event: resize_surface ERR {e}")),
                            }
                            match o.pixels.resize_buffer(o.surface_width, o.surface_height) {
                                Ok(()) => log("event: resize_buffer ok"),
                                Err(e) => log(format!("event: resize_buffer ERR {e}")),
                            }
                            o.window.request_redraw();
                        } else {
                            log("event: Resized ignored (zero dimension)");
                        }
                    }
                    WindowEvent::Moved(pos) => {
                        log(format!(
                            "event: Moved ({}, {}) display_id={}",
                            pos.x, pos.y, overlays[idx].display_id
                        ));
                    }
                    WindowEvent::CursorMoved { position, .. } => {
                        view_state.last_cursor_pos = (position.x as f32, position.y as f32);
                        view_state.active_window = Some(window_id);

                        if let Some((start_x, start_y)) = view_state.drag_start {
                            let dx = position.x as f32 - start_x;
                            let dy = position.y as f32 - start_y;
                            view_state.offset_x += dx;
                            view_state.offset_y += dy;
                            view_state.drag_start = Some((position.x as f32, position.y as f32));
                            request_redraw_all(&overlays);
                        }
                    }
                    WindowEvent::MouseInput { state, button, .. } => {
                        log(format!(
                            "event: MouseInput {button:?} {state:?} display_id={}",
                            overlays[idx].display_id
                        ));
                        match state {
                            ElementState::Pressed => {
                                if button == winit::event::MouseButton::Left {
                                    view_state.drag_start = Some(view_state.last_cursor_pos);
                                    view_state.active_window = Some(window_id);
                                }
                            }
                            ElementState::Released => {
                                view_state.drag_start = None;
                            }
                        }
                    }
                    WindowEvent::MouseWheel { delta, phase, .. } => {
                        if phase == TouchPhase::Moved || phase == TouchPhase::Started {
                            view_state.active_window = Some(window_id);
                            match delta {
                                MouseScrollDelta::LineDelta(_, y) => {
                                    apply_zoom(&mut view_state, 1.0 + (y * 0.1));
                                    request_redraw_all(&overlays);
                                }
                                MouseScrollDelta::PixelDelta(pos) => {
                                    let zoom_delta = pos.y as f32;
                                    if zoom_delta.abs() > 0.1 {
                                        apply_zoom(
                                            &mut view_state,
                                            1.0 + (zoom_delta * 0.005),
                                        );
                                    }
                                    request_redraw_all(&overlays);
                                }
                            }
                        }
                    }
                    WindowEvent::KeyboardInput { input, .. } => {
                        if input.state == ElementState::Pressed {
                            log(format!(
                                "event: KeyPressed virtual={:?} scancode={} display_id={}",
                                input.virtual_keycode,
                                input.scancode,
                                overlays[idx].display_id
                            ));
                            if let Some(VirtualKeyCode::Q) = input.virtual_keycode {
                                log("event: quit key (q)");
                                restore_and_exit(&previous_app, control_flow);
                            }
                        }
                    }
                    WindowEvent::ScaleFactorChanged {
                        scale_factor,
                        new_inner_size,
                    } => {
                        log(format!(
                            "event: ScaleFactorChanged scale={scale_factor} new_inner={}x{} display_id={}",
                            new_inner_size.width,
                            new_inner_size.height,
                            overlays[idx].display_id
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
                }
            }
            Event::RedrawRequested(window_id) => {
                let Some(idx) = overlays.iter().position(|o| o.id() == window_id) else {
                    return;
                };
                let o = &mut overlays[idx];
                redraw_count += 1;
                let first = !logged_first_redraw.get(&window_id).copied().unwrap_or(false);
                if first {
                    logged_first_redraw.insert(window_id, true);
                    log(format!(
                        "event: first RedrawRequested display_id={} buffer {}x{} zoom={}",
                        o.display_id, o.surface_width, o.surface_height, view_state.zoom
                    ));
                    #[cfg(target_os = "macos")]
                    macos::dump_winit_window("event: first redraw window", &o.window);
                } else if redraw_count <= 3 || redraw_count % 120 == 0 {
                    log(format!(
                        "event: RedrawRequested #{redraw_count} display_id={} zoom={:.3} offset=({:.1},{:.1})",
                        o.display_id, view_state.zoom, view_state.offset_x, view_state.offset_y
                    ));
                }
                let t0 = Instant::now();
                render(
                    o.pixels.frame_mut(),
                    &o.screenshot,
                    &view_state,
                    o.surface_width,
                    o.surface_height,
                );
                let render_cpu = t0.elapsed();
                match o.pixels.render() {
                    Ok(()) => {
                        if first || redraw_count <= 2 {
                            log(format!(
                                "event: pixels.render ok display_id={} (cpu fill {render_cpu:?})",
                                o.display_id
                            ));
                        }
                    }
                    Err(e) => {
                        log(format!(
                            "event: pixels.render ERR display_id={} {e} — exiting",
                            o.display_id
                        ));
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
