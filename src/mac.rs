#[cfg(target_os = "macos")]
mod imp {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{MainThreadMarker, NSString};

    pub fn hide_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).hide(None);
        }
    }

    /// Move the traffic lights into leo's 52px top bar, as leo notes does (Tauri's
    /// traffic_light_position): grow the title bar container, then place the three buttons.
    pub fn place_traffic_lights(x: f64, y: f64) {
        use objc2_app_kit::NSWindowButton;
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        let Some(win) = (unsafe { app.windows().firstObject() }) else { return };
        let buttons = [NSWindowButton::NSWindowCloseButton, NSWindowButton::NSWindowMiniaturizeButton, NSWindowButton::NSWindowZoomButton]
            .map(|b| win.standardWindowButton(b));
        let [Some(close), Some(mini), Some(zoom)] = buttons else { return };
        unsafe {
            let Some(container) = close.superview().and_then(|v| v.superview()) else { return };
            let height = close.frame().size.height + y;
            let mut bar = container.frame();
            bar.size.height = height;
            bar.origin.y = win.frame().size.height - height;
            container.setFrame(bar);
            let gap = mini.frame().origin.x - close.frame().origin.x;
            for (i, b) in [close, mini, zoom].iter().enumerate() {
                let mut origin = b.frame().origin;
                origin.x = x + i as f64 * gap;
                b.setFrameOrigin(origin);
            }
        }
    }

    /// Scripted runs: show the window on every Space, over full-screen apps, without activating leo,
    /// because AppKit stops drawing a window nobody can see.
    pub fn show_for_tests() {
        use objc2_app_kit::NSWindowCollectionBehavior as B;
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(win) = (unsafe { NSApplication::sharedApplication(mtm).windows().firstObject() }) else { return };
        unsafe {
            win.setCollectionBehavior(B::CanJoinAllSpaces | B::FullScreenAuxiliary);
            // NSFloatingWindowLevel: stays above other apps' windows, so it keeps painting.
            win.setLevel(3);
            win.orderFrontRegardless();
        }
    }

    /// CoreGraphics id of leo's window, for `screencapture -l` in tests.
    pub fn window_number() -> Option<isize> {
        let mtm = MainThreadMarker::new()?;
        let win = unsafe { NSApplication::sharedApplication(mtm).windows().firstObject() }?;
        Some(unsafe { win.windowNumber() })
    }

    pub fn set_badge(label: Option<&str>) {
        if let Some(mtm) = MainThreadMarker::new() {
            let tile = unsafe { NSApplication::sharedApplication(mtm).dockTile() };
            let s = label.map(NSString::from_str);
            unsafe { tile.setBadgeLabel(s.as_deref()) };
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn hide_app() {}
    pub fn place_traffic_lights(_: f64, _: f64) {}
    pub fn show_for_tests() {}
    pub fn window_number() -> Option<isize> {
        None
    }
    pub fn set_badge(_: Option<&str>) {}
}

pub use imp::*;
