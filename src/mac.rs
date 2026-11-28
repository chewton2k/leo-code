#[cfg(target_os = "macos")]
mod imp {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{MainThreadMarker, NSString};

    pub fn hide_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).hide(None);
        }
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
    pub fn set_badge(_: Option<&str>) {}
}

pub use imp::*;
