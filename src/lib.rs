//! Platform-independent logic for moomer.
//!
//! Kept free of windowing / screenshot crates so `cargo test --lib` and
//! `cargo clippy --lib` can run on Linux CI without macOS or a display.

/// App / process names that should not be treated as the "previous app"
/// to restore when quitting (launchers, terminals that spawned us, etc.).
pub fn is_launcher_name(name: &str) -> bool {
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

/// Zoom / pan state for the screenshot overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewState {
    pub zoom: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub drag_start: Option<(f32, f32)>,
    /// Cursor in physical window pixels (zoom pivots around this).
    pub last_cursor_pos: (f32, f32),
}

impl ViewState {
    pub fn new() -> Self {
        Self {
            zoom: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            drag_start: None,
            last_cursor_pos: (0.0, 0.0),
        }
    }
}

impl Default for ViewState {
    fn default() -> Self {
        Self::new()
    }
}

/// Multiply zoom by `zoom_factor`, clamped to \[0.1, 10.0\], pivoting on the cursor.
pub fn apply_zoom(view_state: &mut ViewState, zoom_factor: f32) {
    let new_zoom = (view_state.zoom * zoom_factor).clamp(0.1, 10.0);
    let cursor_x = view_state.last_cursor_pos.0;
    let cursor_y = view_state.last_cursor_pos.1;
    let actual_zoom_factor = new_zoom / view_state.zoom;
    view_state.zoom = new_zoom;
    view_state.offset_x = cursor_x - (cursor_x - view_state.offset_x) * actual_zoom_factor;
    view_state.offset_y = cursor_y - (cursor_y - view_state.offset_y) * actual_zoom_factor;
}

/// Map a window pixel to source (screenshot) coordinates under the current view transform.
pub fn source_coords(x: f32, y: f32, view: &ViewState) -> (f32, f32) {
    (
        (x - view.offset_x) / view.zoom,
        (y - view.offset_y) / view.zoom,
    )
}

/// Prefer actual capture pixel size; fall back to logical size × scale factor.
pub fn physical_dims(
    image_w: u32,
    image_h: u32,
    logical_w: u32,
    logical_h: u32,
    scale_factor: f32,
) -> (u32, u32) {
    if image_w > 0 && image_h > 0 {
        (image_w, image_h)
    } else {
        (
            (logical_w as f32 * scale_factor).round() as u32,
            (logical_h as f32 * scale_factor).round() as u32,
        )
    }
}

/// Lightweight capture/display metadata used for monitor pairing (no bitmap).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayMeta {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    /// Physical capture size when known; (0,0) means “use logical × scale”.
    pub image_w: u32,
    pub image_h: u32,
}

impl DisplayMeta {
    pub fn physical_size(&self) -> (u32, u32) {
        physical_dims(
            self.image_w,
            self.image_h,
            self.width,
            self.height,
            self.scale_factor,
        )
    }
}

/// Score how well a capture matches a monitor. Lower is better.
///
/// Used on non-macOS fuzzy matching; also unit-tested so the threshold
/// behaviour stays documented.
pub fn capture_monitor_match_score(
    cap: &DisplayMeta,
    mon_w: u32,
    mon_h: u32,
    mon_x: i32,
    mon_y: i32,
    mon_scale: f64,
) -> i64 {
    let (pw, ph) = cap.physical_size();
    let mon_logical_w = (mon_w as f64 / mon_scale).round() as i64;
    let mon_logical_h = (mon_h as f64 / mon_scale).round() as i64;
    let dw = (pw as i64 - mon_w as i64).abs();
    let dh = (ph as i64 - mon_h as i64).abs();
    let dlw = (cap.width as i64 - mon_logical_w).abs();
    let dlh = (cap.height as i64 - mon_logical_h).abs();
    let expected_x = (cap.x as f64 * cap.scale_factor as f64).round() as i64;
    let expected_y = (cap.y as f64 * cap.scale_factor as f64).round() as i64;
    let dpos = (expected_x - mon_x as i64).abs() + (expected_y - mon_y as i64).abs();
    (dw + dh).min(dlw + dlh) * 1000 + dpos
}

/// Reject clearly wrong fuzzy matches (e.g. 2560 capture onto 1512 monitor).
pub const MATCH_SCORE_REJECT: i64 = 200_000;

/// Pick the best unused capture for a monitor by score, or `None` if all rejected.
pub fn best_capture_for_monitor(
    captures: &[DisplayMeta],
    used: &[bool],
    mon_w: u32,
    mon_h: u32,
    mon_x: i32,
    mon_y: i32,
    mon_scale: f64,
) -> Option<usize> {
    let mut best: Option<(usize, i64)> = None;
    for (i, cap) in captures.iter().enumerate() {
        if used.get(i).copied().unwrap_or(true) {
            continue;
        }
        let score = capture_monitor_match_score(cap, mon_w, mon_h, mon_x, mon_y, mon_scale);
        if score > MATCH_SCORE_REJECT {
            continue;
        }
        if best.map(|(_, s)| score < s).unwrap_or(true) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_names_are_detected() {
        assert!(is_launcher_name("Raycast"));
        assert!(is_launcher_name("ghostty"));
        assert!(is_launcher_name("Terminal"));
        assert!(is_launcher_name("Alfred 5"));
        assert!(!is_launcher_name("Firefox"));
        assert!(!is_launcher_name("Code"));
    }

    #[test]
    fn apply_zoom_clamps_min_and_max() {
        let mut v = ViewState::new();
        v.last_cursor_pos = (100.0, 100.0);
        apply_zoom(&mut v, 0.001);
        assert!((v.zoom - 0.1).abs() < 1e-5);

        v.zoom = 1.0;
        apply_zoom(&mut v, 1000.0);
        assert!((v.zoom - 10.0).abs() < 1e-5);
    }

    #[test]
    fn apply_zoom_keeps_point_under_cursor_stable() {
        let mut v = ViewState::new();
        v.last_cursor_pos = (200.0, 100.0);
        // Source point under cursor at zoom=1, offset=0 is (200, 100).
        let (sx0, sy0) = source_coords(200.0, 100.0, &v);
        apply_zoom(&mut v, 2.0);
        let (sx1, sy1) = source_coords(200.0, 100.0, &v);
        assert!((sx0 - sx1).abs() < 1e-3, "sx {sx0} vs {sx1}");
        assert!((sy0 - sy1).abs() < 1e-3, "sy {sy0} vs {sy1}");
        assert!((v.zoom - 2.0).abs() < 1e-5);
    }

    #[test]
    fn apply_zoom_with_existing_offset_still_pivots() {
        let mut v = ViewState {
            zoom: 1.5,
            offset_x: 40.0,
            offset_y: -10.0,
            drag_start: None,
            last_cursor_pos: (50.0, 80.0),
        };
        let before = source_coords(50.0, 80.0, &v);
        apply_zoom(&mut v, 1.2);
        let after = source_coords(50.0, 80.0, &v);
        assert!((before.0 - after.0).abs() < 1e-3);
        assert!((before.1 - after.1).abs() < 1e-3);
    }

    #[test]
    fn physical_dims_prefers_image_size() {
        assert_eq!(physical_dims(3024, 1964, 1512, 982, 2.0), (3024, 1964));
        assert_eq!(physical_dims(0, 0, 1512, 982, 2.0), (3024, 1964));
        assert_eq!(physical_dims(0, 0, 2560, 1440, 1.0), (2560, 1440));
    }

    #[test]
    fn match_score_prefers_same_size_display() {
        let laptop = DisplayMeta {
            id: 1,
            x: 0,
            y: 0,
            width: 1512,
            height: 982,
            scale_factor: 2.0,
            is_primary: true,
            image_w: 3024,
            image_h: 1964,
        };
        let external = DisplayMeta {
            id: 2,
            x: 1512,
            y: 0,
            width: 2560,
            height: 1440,
            scale_factor: 1.0,
            is_primary: false,
            image_w: 2560,
            image_h: 1440,
        };

        // External monitor physical size 2560x1440.
        let score_ext = capture_monitor_match_score(&external, 2560, 1440, 3024, 0, 1.0);
        let score_laptop_on_ext = capture_monitor_match_score(&laptop, 2560, 1440, 3024, 0, 1.0);
        assert!(
            score_ext < score_laptop_on_ext,
            "external capture should score better on external monitor: {score_ext} vs {score_laptop_on_ext}"
        );
    }

    #[test]
    fn best_capture_rejects_obvious_mismatch_when_only_one_option() {
        // Regression: a single external capture must NOT glue onto the laptop
        // just because it is the only unused capture.
        let external = DisplayMeta {
            id: 2,
            x: 1512,
            y: 0,
            width: 2560,
            height: 1440,
            scale_factor: 1.0,
            is_primary: false,
            image_w: 2560,
            image_h: 1440,
        };
        let captures = [external];
        let used = [false];
        // Laptop physical-ish size.
        let idx = best_capture_for_monitor(&captures, &used, 3024, 1964, 0, 0, 2.0);
        assert!(
            idx.is_none(),
            "fuzzy match must reject 2560x1440 capture for 3024x1964 laptop"
        );
    }

    #[test]
    fn best_capture_picks_exact_match() {
        let laptop = DisplayMeta {
            id: 1,
            x: 0,
            y: 0,
            width: 1512,
            height: 982,
            scale_factor: 2.0,
            is_primary: true,
            image_w: 3024,
            image_h: 1964,
        };
        let external = DisplayMeta {
            id: 2,
            x: 1512,
            y: 0,
            width: 2560,
            height: 1440,
            scale_factor: 1.0,
            is_primary: false,
            image_w: 2560,
            image_h: 1440,
        };
        let captures = [laptop, external];
        let used = [false, false];
        let idx = best_capture_for_monitor(&captures, &used, 2560, 1440, 1512, 0, 1.0);
        assert_eq!(idx, Some(1));
    }

    #[test]
    fn source_coords_identity_at_default_view() {
        let v = ViewState::new();
        assert_eq!(source_coords(10.0, 20.0, &v), (10.0, 20.0));
    }
}
