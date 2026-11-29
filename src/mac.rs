#[cfg(target_os = "macos")]
mod imp {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{MainThreadMarker, NSString};

    pub fn hide_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).hide(None);
        }
    }

    /// Cmd+V that egui cannot see: a file copied in Finder or an image on the pasteboard. `on`
    /// returns true when it took the paste, and then the key press stops here.
    pub fn watch_paste(on: impl Fn(super::Pasted) -> bool + 'static) {
        use objc2_app_kit::{
            NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSEventMask, NSEventModifierFlags, NSPasteboard, NSPasteboardTypeFileURL,
            NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
        };
        use objc2_foundation::{NSDictionary, NSURL};
        use std::ptr::NonNull;
        use std::sync::Once;

        static INSTALL: Once = Once::new();
        let Some(_mtm) = MainThreadMarker::new() else { return };
        INSTALL.call_once(|| {
            let v = NSString::from_str("v");
            let handler = block2::RcBlock::new(move |event: NonNull<NSEvent>| {
                // AppKit calls the monitor on the main thread with a live event.
                let pasted = unsafe {
                    let key_event = event.as_ref();
                    if !key_event.modifierFlags().contains(NSEventModifierFlags::NSEventModifierFlagCommand)
                        || !key_event.charactersIgnoringModifiers().is_some_and(|key| key.isEqualToString(&v))
                    {
                        return event.as_ptr();
                    }
                    let board = NSPasteboard::generalPasteboard();
                    // shortcut: only the first of several copied files, until someone needs more.
                    if let Some(url) = board.stringForType(NSPasteboardTypeFileURL) {
                        NSURL::URLWithString(&url).and_then(|u| u.path()).map(|p| super::Pasted::File(p.to_string().into()))
                    } else if board.stringForType(NSPasteboardTypeString).is_some() {
                        None
                    } else {
                        board
                            .dataForType(NSPasteboardTypePNG)
                            .or_else(|| {
                                let tiff = board.dataForType(NSPasteboardTypeTIFF)?;
                                NSBitmapImageRep::imageRepWithData(&tiff)?
                                    .representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
                            })
                            .filter(|data| !data.is_empty())
                            .map(|png| super::Pasted::Image(png.bytes().to_vec()))
                    }
                };
                match pasted {
                    Some(p) if on(p) => std::ptr::null_mut(),
                    _ => event.as_ptr(),
                }
            });
            // The monitor lives for the whole app, so its token is never released.
            std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) });
        });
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
    pub fn watch_paste(_: impl Fn(super::Pasted) -> bool + 'static) {}
    pub fn place_traffic_lights(_: f64, _: f64) {}
    pub fn show_for_tests() {}
    pub fn window_number() -> Option<isize> {
        None
    }
    pub fn set_badge(_: Option<&str>) {}
}

/// What a Cmd+V carried that egui does not deliver.
pub enum Pasted {
    Image(Vec<u8>),
    File(std::path::PathBuf),
}

pub use imp::*;
