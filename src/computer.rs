//! Computer use for agents through leo_run: screenshots plus mouse and keyboard input posted with
//! CoreGraphics. Coordinates are screen points with a top-left origin (screenshot pixels / scale).

const CMD: u64 = 0x10_0000;
const SHIFT: u64 = 0x2_0000;
const CTRL: u64 = 0x4_0000;
const ALT: u64 = 0x8_0000;
const FN: u64 = 0x80_0000;

const MODIFIERS: &[(&str, u64)] = &[
    ("cmd", CMD), ("command", CMD), ("shift", SHIFT), ("ctrl", CTRL), ("control", CTRL),
    ("alt", ALT), ("option", ALT), ("opt", ALT), ("fn", FN),
];

/// ANSI virtual keycodes: the character at byte index i has keycode i ('\0' marks gaps).
const CHARS: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`";

const NAMED: &[(&str, u16)] = &[
    ("return", 0x24), ("enter", 0x24), ("tab", 0x30), ("space", 0x31), ("delete", 0x33), ("backspace", 0x33),
    ("escape", 0x35), ("esc", 0x35), ("forwarddelete", 0x75), ("home", 0x73), ("end", 0x77), ("pageup", 0x74),
    ("pagedown", 0x79), ("left", 0x7B), ("right", 0x7C), ("down", 0x7D), ("up", 0x7E),
    ("f1", 0x7A), ("f2", 0x78), ("f3", 0x63), ("f4", 0x76), ("f5", 0x60), ("f6", 0x61),
    ("f7", 0x62), ("f8", 0x64), ("f9", 0x65), ("f10", 0x6D), ("f11", 0x67), ("f12", 0x6F),
];

const SCREEN_PERMISSION: &str = "Leo Code needs Screen Recording permission: System Settings > Privacy & Security > Screen Recording";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const INPUT_PERMISSION: &str = "Leo Code needs Accessibility permission: System Settings > Privacy & Security > Accessibility";

/// "cmd+shift+t" -> (virtual keycode, CGEventFlags).
pub(crate) fn parse_combo(combo: &str) -> Result<(u16, u64), String> {
    let combo = combo.trim().to_lowercase();
    let mut parts: Vec<&str> = combo.split('+').map(str::trim).collect();
    let key = parts.pop().filter(|k| !k.is_empty()).ok_or("empty key combo")?;
    let mut flags = 0;
    for m in parts {
        flags |= MODIFIERS.iter().find(|(n, _)| *n == m).ok_or_else(|| format!("unknown modifier {m:?}"))?.1;
    }
    let code = NAMED.iter().find(|(n, _)| *n == key).map(|(_, c)| *c).or_else(|| {
        let mut cs = key.chars();
        match (cs.next(), cs.next()) {
            (Some(c), None) if c != '\0' => CHARS.find(c).map(|i| i as u16),
            _ => None,
        }
    });
    Ok((code.ok_or_else(|| format!("unknown key {key:?}"))?, flags))
}

/// Scroll lines per call, bounded so negating or casting to the event's i32 never overflows.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn scroll_lines(n: i32) -> i32 {
    n.clamp(-1000, 1000)
}

/// Width and height from a PNG's IHDR chunk.
pub(crate) fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
    Some((be(16), be(20)))
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use serde_json::{Value, json};
    use std::ffi::c_void;
    use std::io::Read;
    use std::path::Path;
    use std::time::Duration;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    type Event = *mut c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
        fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: CGPoint, button: u32) -> Event;
        fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> Event;
        fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, wheel1: i32, wheel2: i32, wheel3: i32) -> Event;
        fn CGEventKeyboardSetUnicodeString(event: Event, len: usize, text: *const u16);
        fn CGEventSetFlags(event: Event, flags: u64);
        fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
        fn CGEventPost(tap: u32, event: Event);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }

    const HID_TAP: u32 = 0;
    const MOUSE_MOVED: u32 = 5;
    const CLICK_STATE: u32 = 1;
    const SCROLL_LINES: u32 = 1;
    const GAP: Duration = Duration::from_millis(30);

    fn trusted() -> Result<(), String> {
        if unsafe { AXIsProcessTrusted() } != 0 { Ok(()) } else { Err(INPUT_PERMISSION.into()) }
    }

    /// Post and release an event; a null event (allocation failed) is an error.
    fn post(event: Event) -> Result<(), String> {
        if event.is_null() {
            return Err("could not create the input event".into());
        }
        unsafe {
            CGEventPost(HID_TAP, event);
            CFRelease(event);
        }
        Ok(())
    }

    fn mouse(kind: u32, x: f64, y: f64, button: u32, clicks: i64) -> Result<(), String> {
        let e = unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, CGPoint { x, y }, button) };
        if !e.is_null() && clicks > 0 {
            unsafe { CGEventSetIntegerValueField(e, CLICK_STATE, clicks) };
        }
        post(e)
    }

    fn keyboard(code: u16, down: bool, flags: u64, text: &[u16]) -> Result<(), String> {
        let e = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), code, down) };
        if !e.is_null() {
            unsafe {
                CGEventSetFlags(e, flags);
                if !text.is_empty() {
                    CGEventKeyboardSetUnicodeString(e, text.len(), text.as_ptr());
                }
            }
        }
        post(e)
    }

    fn press(code: u16, flags: u64) -> Result<(), String> {
        keyboard(code, true, flags, &[])?;
        std::thread::sleep(GAP);
        keyboard(code, false, flags, &[])
    }

    pub fn may_record() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() }
    }

    pub fn window_picture(window: u32) -> Option<Vec<u8>> {
        let path = std::env::temp_dir().join(format!("leo-window-{}.png", uuid::Uuid::new_v4()));
        let mut capture = std::process::Command::new("/usr/sbin/screencapture");
        capture.args(["-x", "-o", "-t", "png", "-l", &window.to_string()]).arg(&path);
        let _ = crate::env::run_capped(&mut capture, Duration::from_secs(15), 0);
        let bytes = std::fs::read(&path);
        let _ = std::fs::remove_file(&path);
        bytes.ok().filter(|bytes| png_size(bytes).is_some())
    }

    pub fn screenshot(dir: &Path) -> Result<Value, String> {
        if !unsafe { CGPreflightScreenCaptureAccess() } {
            return Err(SCREEN_PERMISSION.into());
        }
        let dir = dir.join("screenshots");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
        let mut capture = std::process::Command::new("/usr/sbin/screencapture");
        capture.args(["-x", "-m", "-t", "png"]).arg(&path);
        crate::env::run_capped(&mut capture, std::time::Duration::from_secs(15), 0).map_err(|e| format!("screencapture: {e}"))?;
        let mut head = Vec::new();
        let _ = std::fs::File::open(&path).and_then(|f| f.take(24).read_to_end(&mut head));
        let (width, height) = png_size(&head).ok_or(SCREEN_PERMISSION)?;
        let points = unsafe { CGDisplayBounds(CGMainDisplayID()) }.size.width;
        let scale = if points > 0.0 { width as f64 / points } else { 1.0 };
        Ok(json!({"path": path, "width": width, "height": height, "scale": scale}))
    }

    pub fn click(x: f64, y: f64, button: &str, double: bool) -> Result<(), String> {
        trusted()?;
        let (down, up, b) = match button {
            "left" => (1, 2, 0),
            "right" => (3, 4, 1),
            _ => return Err(format!("unknown button {button:?}; use \"left\" or \"right\"")),
        };
        mouse(MOUSE_MOVED, x, y, 0, 0)?;
        let n = if double { 2 } else { 1 };
        for clicks in 1..=n {
            mouse(down, x, y, b, clicks)?;
            std::thread::sleep(GAP);
            mouse(up, x, y, b, clicks)?;
        }
        Ok(())
    }

    pub fn move_to(x: f64, y: f64) -> Result<(), String> {
        trusted()?;
        mouse(MOUSE_MOVED, x, y, 0, 0)
    }

    /// Positive dy scrolls down, positive dx scrolls right, in lines.
    pub fn scroll(dx: i32, dy: i32) -> Result<(), String> {
        trusted()?;
        let (dx, dy) = (scroll_lines(dx), scroll_lines(dy));
        post(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), SCROLL_LINES, 2, -dy, -dx, 0) })
    }

    pub fn type_text(text: &str) -> Result<(), String> {
        trusted()?;
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                press(0x24, 0)?;
            }
            let mut chunk: Vec<u16> = Vec::new();
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                let mut buf = [0u16; 2];
                chunk.extend_from_slice(c.encode_utf16(&mut buf));
                if chunk.len() >= 18 || chars.peek().is_none() {
                    keyboard(0, true, 0, &chunk)?;
                    keyboard(0, false, 0, &chunk)?;
                    chunk.clear();
                    std::thread::sleep(GAP);
                }
            }
        }
        Ok(())
    }

    pub fn key(combo: &str) -> Result<(), String> {
        let (code, flags) = parse_combo(combo)?;
        trusted()?;
        press(code, flags)
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use serde_json::Value;
    use std::path::Path;

    const NO: &str = "computer use needs macOS";
    pub fn may_record() -> bool {
        false
    }
    pub fn window_picture(_: u32) -> Option<Vec<u8>> {
        None
    }
    pub fn screenshot(_: &Path) -> Result<Value, String> {
        let _ = super::SCREEN_PERMISSION;
        Err(NO.into())
    }
    pub fn click(_: f64, _: f64, _: &str, _: bool) -> Result<(), String> {
        Err(NO.into())
    }
    pub fn move_to(_: f64, _: f64) -> Result<(), String> {
        Err(NO.into())
    }
    pub fn scroll(_: i32, _: i32) -> Result<(), String> {
        Err(NO.into())
    }
    pub fn type_text(_: &str) -> Result<(), String> {
        Err(NO.into())
    }
    pub fn key(_: &str) -> Result<(), String> {
        Err(NO.into())
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_map_to_keycodes_and_flags() {
        assert_eq!(parse_combo("cmd+shift+t").unwrap(), (0x11, CMD | SHIFT));
        assert_eq!(parse_combo("Return").unwrap(), (0x24, 0));
        assert_eq!(parse_combo("ctrl+alt+escape").unwrap(), (0x35, CTRL | ALT));
        assert_eq!(parse_combo("a").unwrap(), (0x00, 0));
        assert_eq!(parse_combo("b").unwrap(), (0x0B, 0));
        assert_eq!(parse_combo("cmd+1").unwrap(), (0x12, CMD));
        assert_eq!(parse_combo("0").unwrap(), (0x1D, 0));
        assert_eq!(parse_combo("l").unwrap(), (0x25, 0));
        assert_eq!(parse_combo("m").unwrap(), (0x2E, 0));
        assert_eq!(parse_combo("`").unwrap(), (0x32, 0));
        for (name, code) in [("tab", 0x30), ("space", 0x31), ("delete", 0x33), ("up", 0x7E), ("down", 0x7D), ("left", 0x7B), ("right", 0x7C)] {
            assert_eq!(parse_combo(name).unwrap(), (code, 0), "{name}");
        }
        for bad in ["", "cmd+", "hyper+a", "cmd+nope"] {
            assert!(parse_combo(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn scroll_lines_are_bounded_before_negating() {
        assert_eq!(scroll_lines(i32::MIN), -1000);
        assert_eq!(scroll_lines(i32::MAX), 1000);
        assert_eq!(scroll_lines(-1e10 as i32), -1000);
        assert_eq!(-scroll_lines(i32::MIN), 1000);
        assert_eq!(scroll_lines(7), 7);
    }

    #[test]
    fn png_size_reads_the_ihdr_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&2880u32.to_be_bytes());
        png.extend_from_slice(&1800u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((2880, 1800)));
        assert_eq!(png_size(&png[..20]), None);
        assert_eq!(png_size(b""), None);
        png[1] = b'X';
        assert_eq!(png_size(&png), None);
    }
}
