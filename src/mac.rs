#[cfg(target_os = "macos")]
mod imp {
    use objc2::{ClassType, DeclaredClass};
    use objc2::rc::{Retained, Weak};
    use objc2_app_kit::{NSApplication, NSWindow};
    use objc2_foundation::{MainThreadMarker, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
    use objc2_web_kit::WKNavigationDelegate;

    thread_local! {
        static MAIN: std::cell::OnceCell<Weak<NSWindow>> = const { std::cell::OnceCell::new() };
    }

    fn leos_windows() -> Vec<Retained<NSWindow>> {
        let (Some(mtm), Some(winits)) = (MainThreadMarker::new(), objc2::runtime::AnyClass::get("WinitWindow")) else { return vec![] };
        let windows = NSApplication::sharedApplication(mtm).windows();
        windows.iter_retained().filter(|window| window.isKindOfClass(winits) || window.isKindOfClass(PopoutPanel::class())).collect()
    }

    fn main_window() -> Option<Retained<NSWindow>> {
        MAIN.with(|main| {
            if let Some(known) = main.get() {
                return known.load();
            }
            let first = leos_windows().into_iter().next()?;
            let _ = main.set(Weak::from_retained(&first));
            Some(first)
        })
    }

    pub fn screens() -> Vec<[f64; 4]> {
        let Some(mtm) = MainThreadMarker::new() else { return vec![] };
        let all = objc2_app_kit::NSScreen::screens(mtm);
        let Some(top) = all.iter().next().map(|first| first.frame().size.height) else { return vec![] };
        let home = main_window().and_then(|window| window.screen()).map(|screen| screen.visibleFrame());
        let mut areas: Vec<NSRect> = all.iter().map(|screen| screen.visibleFrame()).collect();
        areas.sort_by_key(|area| Some(*area) != home);
        areas.iter().map(|area| [area.origin.x, top - area.origin.y - area.size.height, area.size.width, area.size.height]).collect()
    }

    pub fn ready_for_popout() {
        let Some(mtm) = MainThreadMarker::new() else { return };
        NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
        extern "C" fn panel(_: *mut std::ffi::c_void, _: *mut std::ffi::c_void) -> *mut NSWindow {
            unsafe { objc2::msg_send![PopoutPanel::class(), alloc] }
        }
        let Some(winits) = objc2::runtime::AnyClass::get("WinitWindow").filter(|_| main_window().is_some()) else { return };
        if PopoutPanel::class().instance_size() < winits.instance_size() {
            return;
        }
        unsafe {
            let imp: unsafe extern "C" fn() = std::mem::transmute(panel as extern "C" fn(_, _) -> _);
            let maker = objc2::ffi::object_getClass((winits as *const objc2::runtime::AnyClass).cast());
            objc2::ffi::class_addMethod(maker.cast_mut(), objc2::sel!(alloc).as_ptr(), Some(imp), c"@@:".as_ptr());
        }
    }

    objc2::declare_class!(
        struct PopoutPanel;

        unsafe impl ClassType for PopoutPanel {
            #[inherits(NSWindow, objc2_app_kit::NSResponder, objc2_foundation::NSObject)]
            type Super = objc2_app_kit::NSPanel;
            type Mutability = objc2::mutability::MainThreadOnly;
            const NAME: &'static str = "LeoPopoutPanel";
        }

        impl DeclaredClass for PopoutPanel {}

        unsafe impl PopoutPanel {
            #[method(canBecomeKeyWindow)]
            fn can_become_key_window(&self) -> bool {
                true
            }
        }
    );

    const POPOUT_CORNER: f64 = 16.0;

    fn outline(window: &NSWindow, ink: [u8; 3]) {
        use objc2::runtime::AnyObject;
        #[repr(C)]
        struct CgColor([u8; 0]);
        unsafe impl objc2::RefEncode for CgColor {
            const ENCODING_REF: objc2::Encoding = objc2::Encoding::Pointer(&objc2::Encoding::Struct("CGColor", &[]));
        }
        let Some(view) = window.contentView() else { return };
        unsafe {
            let layer: Option<Retained<AnyObject>> = objc2::msg_send_id![&view, layer];
            let Some(layer) = layer else { return };
            let [r, g, b] = ink.map(|part| f64::from(part) / 255.0);
            let colors = objc2::class!(NSColor);
            let edge: Retained<AnyObject> = objc2::msg_send_id![colors, colorWithSRGBRed: r, green: g, blue: b, alpha: 1.0f64];
            let edge: *const CgColor = objc2::msg_send![&edge, CGColor];
            let _: () = objc2::msg_send![&layer, setBorderColor: edge];
            let _: () = objc2::msg_send![&layer, setBorderWidth: 1.0f64];
            let _: () = objc2::msg_send![&layer, setCornerRadius: POPOUT_CORNER];
            let _: () = objc2::msg_send![&layer, setMasksToBounds: true];
            if window.isOpaque() {
                let clear: Retained<AnyObject> = objc2::msg_send_id![colors, clearColor];
                let _: () = objc2::msg_send![window, setBackgroundColor: &*clear];
                window.setOpaque(false);
                window.invalidateShadow();
            }
        }
    }

    pub fn dress_popout(pinned: bool, x: f64, y: f64, edge: [u8; 3]) {
        use objc2_app_kit::{NSWindowButton, NSWindowCollectionBehavior as B, NSWindowStyleMask};
        let Some(main) = main_window() else { return };
        let Some(window) = leos_windows().into_iter().find(|window| *window != main) else { return };
        outline(&window, edge);
        unsafe { window.setHidesOnDeactivate(false) };
        let mut style = window.styleMask();
        style.set(NSWindowStyleMask::NonactivatingPanel, pinned && window.isKindOfClass(PopoutPanel::class()));
        if window.styleMask() != style {
            let typing_in = window.firstResponder();
            window.setStyleMask(style);
            window.makeFirstResponder(typing_in.as_deref());
        }
        for button in [NSWindowButton::NSWindowMiniaturizeButton, NSWindowButton::NSWindowZoomButton] {
            if let Some(button) = window.standardWindowButton(button) {
                button.setHidden(true);
            }
        }
        place_lights(&window, x, y);
        let wanted = if pinned { B::CanJoinAllSpaces | B::FullScreenAuxiliary } else { B::Default };
        unsafe {
            if window.collectionBehavior() != wanted {
                window.setCollectionBehavior(wanted);
            }
        }
    }

    pub fn process_info(pid: u32) -> Option<libc::proc_taskallinfo> {
        let mut info = std::mem::MaybeUninit::<libc::proc_taskallinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_taskallinfo>() as i32;
        let read = unsafe { libc::proc_pidinfo(pid.try_into().ok()?, libc::PROC_PIDTASKALLINFO, 0, info.as_mut_ptr().cast(), size) };
        if read != size {
            return None;
        }
        let info = unsafe { info.assume_init() };
        (info.pbsd.pbi_pid == pid && info.pbsd.pbi_start_tvsec != 0).then_some(info)
    }

    pub fn default_browser() -> Option<std::path::PathBuf> {
        let web = unsafe { objc2_foundation::NSURL::URLWithString(&NSString::from_str("https://example.com")) }?;
        let app = unsafe { objc2_app_kit::NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&web) }?;
        unsafe { app.path() }.map(|path| path.to_string().into())
    }

    pub fn app_icon(path: &str) -> Option<Vec<u8>> {
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSWorkspace};
        objc2::rc::autoreleasepool(|_| unsafe {
            let light_finder = path.ends_with("/Finder.app").then(|| NSString::from_str(&format!("{path}/Contents/Resources/Finder.icns")));
            let image = light_finder
                .and_then(|file| NSImage::initWithContentsOfFile(NSImage::alloc(), &file))
                .unwrap_or_else(|| NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path)));
            let sizes = image.representations();
            let largest = sizes.iter().min_by_key(|size| std::cmp::Reverse(size.pixelsWide()))?;
            let image = NSImage::initWithSize(NSImage::alloc(), largest.size());
            image.addRepresentation(largest);
            let bitmap = NSBitmapImageRep::imageRepWithData(&*image.TIFFRepresentation()?)?;
            let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new())?;
            Some(png.bytes().to_vec())
        })
    }

    pub fn png(tiff: &[u8]) -> Option<Vec<u8>> {
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
        objc2::rc::autoreleasepool(|_| unsafe {
            let bitmap = NSBitmapImageRep::imageRepWithData(&objc2_foundation::NSData::with_bytes(tiff))?;
            let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new())?;
            Some(png.bytes().to_vec())
        })
    }

    pub fn default_app(file: &std::path::Path) -> Option<std::path::PathBuf> {
        let url = unsafe { objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(file.to_str()?)) };
        let app = unsafe { objc2_app_kit::NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url) }?;
        unsafe { app.path() }.map(|path| path.to_string().into())
    }

    pub fn check_spelling(text: &str, done: impl Fn(&[(usize, usize)]) + Send + Sync + 'static) {
        use objc2_foundation::{NSArray, NSInteger, NSOrthography, NSRange, NSTextCheckingResult, NSTextCheckingType};
        use std::ptr::NonNull;

        if MainThreadMarker::new().is_none() {
            return;
        }
        let handler = block2::RcBlock::new(move |_: NSInteger, results: NonNull<NSArray<NSTextCheckingResult>>, _: NonNull<NSOrthography>, _: NSInteger| {
            let flagged: Vec<(usize, usize)> = unsafe {
                let results = results.as_ref();
                results.iter().filter(|found| found.resultType() == NSTextCheckingType::Spelling).map(|found| found.range()).map(|at| (at.location, at.length)).collect()
            };
            done(&flagged);
        });
        let text = NSString::from_str(text);
        unsafe {
            objc2_app_kit::NSSpellChecker::sharedSpellChecker().requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
                &text,
                NSRange::new(0, text.len_utf16()),
                NSTextCheckingType::Spelling.bits(),
                None,
                0,
                Some(&handler),
            );
        }
    }

    pub fn spelling_guesses(word: &str) -> Vec<String> {
        if MainThreadMarker::new().is_none() {
            return vec![];
        }
        let word = NSString::from_str(word);
        let all = objc2_foundation::NSRange::new(0, word.len_utf16());
        unsafe { objc2_app_kit::NSSpellChecker::sharedSpellChecker().guessesForWordRange_inString_language_inSpellDocumentWithTag(all, &word, None, 0) }
            .map(|guesses| guesses.iter().map(|guess| guess.to_string()).collect())
            .unwrap_or_default()
    }

    pub fn learn_spelling(word: &str) {
        if MainThreadMarker::new().is_some() {
            unsafe { objc2_app_kit::NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(word)) };
        }
    }

    pub fn hide_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).hide(None);
        }
    }

    pub fn minimize() {
        if let Some(window) = main_window() {
            window.miniaturize(None);
        }
    }

    pub fn clear_native_quit_shortcut() {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // Leave the native Quit action in the menu and let egui handle its keyboard shortcut.
        unsafe {
            let app = NSApplication::sharedApplication(mtm);
            let Some(menu) = app.mainMenu().and_then(|menu| menu.itemArray().firstObject()).and_then(|item| item.submenu()) else { return };
            if let Some(quit) = menu.itemArray().iter().find(|item| item.action() == Some(objc2::sel!(terminate:))) {
                quit.setKeyEquivalent(&NSString::from_str(""));
            }
        }
    }

    type AskToQuit = Box<dyn Fn() -> bool + Send + Sync>;

    static ASK_TO_QUIT: std::sync::OnceLock<AskToQuit> = std::sync::OnceLock::new();

    pub fn watch_quit(ask: impl Fn() -> bool + Send + Sync + 'static) {
        use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
        type ShouldTerminate = extern "C" fn(&AnyObject, Sel, *mut AnyObject) -> usize;
        type Reopened = extern "C" fn(&AnyObject, Sel, *mut AnyObject, Bool) -> Bool;
        let Some(mtm) = MainThreadMarker::new() else { return };
        if ASK_TO_QUIT.set(Box::new(ask)).is_err() {
            return;
        }
        let app = NSApplication::sharedApplication(mtm);
        unsafe {
            let Some(delegate) = app.delegate() else { return };
            let class: &AnyClass = objc2::msg_send![&*delegate, class];
            let imp = std::mem::transmute::<ShouldTerminate, Imp>(should_terminate);
            let class = std::ptr::from_ref(class).cast_mut().cast();
            objc2::ffi::class_addMethod(class, objc2::sel!(applicationShouldTerminate:).as_ptr(), Some(imp), c"Q@:@".as_ptr());
            let imp = std::mem::transmute::<Reopened, Imp>(reopened);
            objc2::ffi::class_addMethod(class, objc2::sel!(applicationShouldHandleReopen:hasVisibleWindows:).as_ptr(), Some(imp), c"B@:@B".as_ptr());
            app.setDelegate(None);
            app.setDelegate(Some(&delegate));
        }
    }

    extern "C" fn should_terminate(_: &objc2::runtime::AnyObject, _: objc2::runtime::Sel, _: *mut objc2::runtime::AnyObject) -> usize {
        let stays = !mac_is_closing() && ASK_TO_QUIT.get().is_some_and(|ask| ask());
        usize::from(!stays)
    }

    extern "C" fn reopened(_: &objc2::runtime::AnyObject, _: objc2::runtime::Sel, _: *mut objc2::runtime::AnyObject, _: objc2::runtime::Bool) -> objc2::runtime::Bool {
        let Some(window) = main_window().filter(|window| window.isMiniaturized()) else { return objc2::runtime::Bool::YES };
        unsafe { window.deminiaturize(None) };
        objc2::runtime::Bool::NO
    }

    fn mac_is_closing() -> bool {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send_id};
        let reason = u32::from_be_bytes(*b"why?");
        unsafe {
            let manager: Retained<AnyObject> = msg_send_id![class!(NSAppleEventManager), sharedAppleEventManager];
            let event: Option<Retained<AnyObject>> = msg_send_id![&*manager, currentAppleEvent];
            let Some(event) = event else { return false };
            let attribute: Option<Retained<AnyObject>> = msg_send_id![&*event, attributeDescriptorForKeyword: reason];
            let param: Option<Retained<AnyObject>> = msg_send_id![&*event, paramDescriptorForKeyword: reason];
            attribute.or(param).is_some()
        }
    }

    unsafe extern "C" {
        static _dispatch_main_q: u8;
        fn dispatch_async_f(queue: *const u8, context: *mut std::ffi::c_void, work: extern "C" fn(*mut std::ffi::c_void));
    }

    extern "C" fn come_forward_on_main(_: *mut std::ffi::c_void) {
        come_forward();
    }

    pub fn come_forward() {
        let Some(mtm) = MainThreadMarker::new() else {
            unsafe { dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), come_forward_on_main) };
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        unsafe { app.unhide(None) };
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        if let Some(window) = main_window() {
            unsafe { window.deminiaturize(None) };
            window.makeKeyAndOrderFront(None);
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HotKeyId {
        app: u32,
        at: u32,
    }

    #[repr(C)]
    struct EventKind {
        class: u32,
        kind: u32,
    }

    type HotKeyHandler = extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void, *mut std::ffi::c_void) -> i32;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> *mut std::ffi::c_void;
        fn InstallEventHandler(target: *mut std::ffi::c_void, handler: HotKeyHandler, count: usize, kinds: *const EventKind, data: *mut std::ffi::c_void, out: *mut *mut std::ffi::c_void) -> i32;
        fn GetEventParameter(event: *mut std::ffi::c_void, name: u32, wanted: u32, actual: *mut u32, size: usize, read: *mut usize, out: *mut std::ffi::c_void) -> i32;
        fn RegisterEventHotKey(code: u32, modifiers: u32, id: HotKeyId, target: *mut std::ffi::c_void, options: u32, out: *mut *mut std::ffi::c_void) -> i32;
        fn UnregisterEventHotKey(key: *mut std::ffi::c_void) -> i32;
        fn CopySymbolicHotKeys(out: *mut *mut objc2::runtime::AnyObject) -> i32;
    }

    const LEO: u32 = u32::from_be_bytes(*b"LeoC");
    const HOT_KEY_PRESSED: EventKind = EventKind { class: u32::from_be_bytes(*b"keyb"), kind: 5 };
    const NOT_HANDLED: i32 = -9874;
    const EXCLUSIVE: u32 = 1;
    const FN_KEY: u32 = 1 << 17;
    const FIRST_FN_CODE: u32 = 96;

    type OnHotKey = Box<dyn Fn(u32) + Send + Sync>;

    static ON_HOT_KEY: std::sync::OnceLock<OnHotKey> = std::sync::OnceLock::new();
    static HOT_KEYS: [std::sync::atomic::AtomicPtr<std::ffi::c_void>; 2] = [const { std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()) }; 2];

    pub fn watch_hot_keys(on: impl Fn(u32) + Send + Sync + 'static) {
        if MainThreadMarker::new().is_none() || ON_HOT_KEY.set(Box::new(on)).is_err() {
            return;
        }
        unsafe { InstallEventHandler(GetApplicationEventTarget(), hot_key_pressed, 1, &HOT_KEY_PRESSED, std::ptr::null_mut(), std::ptr::null_mut()) };
    }

    extern "C" fn hot_key_pressed(_: *mut std::ffi::c_void, event: *mut std::ffi::c_void, _: *mut std::ffi::c_void) -> i32 {
        let mut key = HotKeyId { app: 0, at: 0 };
        let (name, kind) = (u32::from_be_bytes(*b"----"), u32::from_be_bytes(*b"hkid"));
        let read = unsafe {
            GetEventParameter(event, name, kind, std::ptr::null_mut(), std::mem::size_of::<HotKeyId>(), std::ptr::null_mut(), (&raw mut key).cast())
        };
        let Some(on) = ON_HOT_KEY.get().filter(|_| read == 0 && key.app == LEO) else { return NOT_HANDLED };
        on(key.at);
        0
    }

    pub fn hold_hot_key(at: usize, keys: Option<(u32, u32)>) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        if MainThreadMarker::new().is_none() {
            return keys.is_none();
        }
        let old = HOT_KEYS[at].swap(std::ptr::null_mut(), SeqCst);
        if !old.is_null() {
            unsafe { UnregisterEventHotKey(old) };
        }
        let Some((code, modifiers)) = keys else { return true };
        if mac_uses(code, modifiers) {
            return false;
        }
        let mut key = std::ptr::null_mut();
        let id = HotKeyId { app: LEO, at: at as u32 };
        unsafe {
            let target = GetApplicationEventTarget();
            if RegisterEventHotKey(code, modifiers, id, target, EXCLUSIVE, &mut key) != 0 {
                return false;
            }
            UnregisterEventHotKey(key);
            key = std::ptr::null_mut();
            if RegisterEventHotKey(code, modifiers, id, target, 0, &mut key) != 0 {
                return false;
            }
        }
        HOT_KEYS[at].store(key, SeqCst);
        true
    }

    fn mac_uses(code: u32, modifiers: u32) -> bool {
        let mut list = std::ptr::null_mut();
        if unsafe { CopySymbolicHotKeys(&mut list) } != 0 {
            return false;
        }
        let wanted = modifiers | if code >= FIRST_FN_CODE { FN_KEY } else { 0 };
        unsafe { owned_entries(list) }.iter().any(|entry| {
            number(entry, "kHISymbolicHotKeyEnabled") != 0.0
                && number(entry, "kHISymbolicHotKeyCode") == f64::from(code)
                && number(entry, "kHISymbolicHotKeyModifiers") == f64::from(wanted)
        })
    }

    unsafe fn owned_entries(list: *mut objc2::runtime::AnyObject) -> Vec<objc2::rc::Retained<objc2::runtime::AnyObject>> {
        let Some(list) = (unsafe { objc2::rc::Retained::from_raw(list) }) else { return vec![] };
        let count: usize = unsafe { objc2::msg_send![&*list, count] };
        (0..count).map(|at| unsafe { objc2::msg_send_id![&*list, objectAtIndex: at] }).collect()
    }

    fn value(entry: &objc2::runtime::AnyObject, name: &str) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
        unsafe { objc2::msg_send_id![entry, objectForKey: &*NSString::from_str(name)] }
    }

    fn number(entry: &objc2::runtime::AnyObject, name: &str) -> f64 {
        value(entry, name).map_or(0.0, |value| unsafe { objc2::msg_send![&*value, doubleValue] })
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> *mut objc2::runtime::AnyObject;
    }

    const ON_SCREEN_WITHOUT_DESKTOP: u32 = 1 | 16;

    pub fn front_window() -> Result<u32, &'static str> {
        const NONE: &str = "No window in front";
        let workspace = unsafe { objc2_app_kit::NSWorkspace::sharedWorkspace() };
        let front: Option<objc2::rc::Retained<objc2::runtime::AnyObject>> = unsafe { objc2::msg_send_id![&*workspace, frontmostApplication] };
        let front = front.ok_or(NONE)?;
        let pid: i32 = unsafe { objc2::msg_send![&*front, processIdentifier] };
        if pid as u32 == std::process::id() {
            return Err("Open the app you want a picture of first");
        }
        let windows = unsafe { owned_entries(CGWindowListCopyWindowInfo(ON_SCREEN_WITHOUT_DESKTOP, 0)) };
        let windows = windows.iter().map(|entry| {
            let side = |name| value(entry, "kCGWindowBounds").map_or(0.0, |bounds| number(&bounds, name));
            super::OnScreen {
                id: number(entry, "kCGWindowNumber") as u32,
                pid: number(entry, "kCGWindowOwnerPID") as i32,
                layer: number(entry, "kCGWindowLayer") as i32,
                alpha: number(entry, "kCGWindowAlpha"),
                size: (side("Width"), side("Height")),
            }
        });
        super::front_of(windows, pid).ok_or(NONE)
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
                    let typed_in = MainThreadMarker::new().and_then(|mtm| key_event.window(mtm));
                    if typed_in.is_some_and(|window| main_window().is_some_and(|main| main != window)) {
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
                if pasted.is_some_and(&on) { std::ptr::null_mut() } else { event.as_ptr() }
            });
            // The monitor lives for the whole app, so its token is never released.
            std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) });
        });
    }

    type KeyDown = extern "C" fn(&objc2::runtime::AnyObject, objc2::runtime::Sel, *mut objc2::runtime::AnyObject);
    type InsertText = extern "C" fn(&objc2::runtime::AnyObject, objc2::runtime::Sel, *const objc2::runtime::AnyObject, objc2_foundation::NSRange);
    type SelectedRange = extern "C" fn(&objc2::runtime::AnyObject, objc2::runtime::Sel) -> objc2_foundation::NSRange;

    static WINIT_TEXT: std::sync::OnceLock<[objc2::runtime::Imp; 3]> = std::sync::OnceLock::new();
    static IN_KEY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn accept_direct_text() {
        use objc2::runtime::{AnyClass, Imp};
        let Some(class) = MainThreadMarker::new().and_then(|_| AnyClass::get("WinitView")) else { return };
        let methods = [objc2::sel!(keyDown:), objc2::sel!(insertText:replacementRange:), objc2::sel!(selectedRange)].map(|name| class.instance_method(name));
        let [Some(key), Some(insert), Some(selected)] = methods else { return };
        if WINIT_TEXT.set([key.implementation(), insert.implementation(), selected.implementation()]).is_err() {
            return;
        }
        unsafe {
            key.set_implementation(std::mem::transmute::<KeyDown, Imp>(key_down));
            insert.set_implementation(std::mem::transmute::<InsertText, Imp>(insert_text));
            selected.set_implementation(std::mem::transmute::<SelectedRange, Imp>(selected_range));
        }
    }

    extern "C" fn key_down(view: &objc2::runtime::AnyObject, name: objc2::runtime::Sel, event: *mut objc2::runtime::AnyObject) {
        use std::sync::atomic::Ordering::SeqCst;
        let Some([winit, ..]) = WINIT_TEXT.get() else { return };
        let outer = IN_KEY.swap(true, SeqCst);
        unsafe { std::mem::transmute::<objc2::runtime::Imp, KeyDown>(*winit)(view, name, event) };
        IN_KEY.store(outer, SeqCst);
    }

    extern "C" fn insert_text(view: &objc2::runtime::AnyObject, name: objc2::runtime::Sel, text: *const objc2::runtime::AnyObject, replaces: objc2_foundation::NSRange) {
        use objc2_foundation::{NSNotFound, NSRange};
        let Some([_, winit, _]) = WINIT_TEXT.get() else { return };
        let insert = |text: *const objc2::runtime::AnyObject| unsafe { std::mem::transmute::<objc2::runtime::Imp, InsertText>(*winit)(view, name, text, replaces) };
        if IN_KEY.load(std::sync::atomic::Ordering::SeqCst) {
            return insert(text);
        }
        let mark = |text: &NSString| {
            let (end, nowhere) = (NSRange::new(text.len_utf16(), 0), NSRange::new(NSNotFound as usize, 0));
            let _: () = unsafe { objc2::msg_send![view, setMarkedText: text, selectedRange: end, replacementRange: nowhere] };
        };
        let Some(words) = (unsafe { text.as_ref() }).map(plain) else { return };
        let composing: bool = unsafe { objc2::msg_send![view, hasMarkedText] };
        let text = match super::direct_text(&words, if composing { 0 } else { replaces.length }) {
            Some(text) => NSString::from_str(&text),
            None if composing && words.is_empty() => NSString::new(),
            None => return,
        };
        if !composing {
            mark(&text);
        }
        insert(std::ptr::from_ref(&*text).cast());
        mark(&NSString::new());
    }

    fn plain(text: &objc2::runtime::AnyObject) -> String {
        let styled: bool = unsafe { objc2::msg_send![text, isKindOfClass: objc2::class!(NSAttributedString)] };
        if styled {
            let text: objc2::rc::Retained<NSString> = unsafe { objc2::msg_send_id![text, string] };
            return text.to_string();
        }
        unsafe { &*std::ptr::from_ref(text).cast::<NSString>() }.to_string()
    }

    extern "C" fn selected_range(view: &objc2::runtime::AnyObject, name: objc2::runtime::Sel) -> objc2_foundation::NSRange {
        match WINIT_TEXT.get().filter(|_| IN_KEY.load(std::sync::atomic::Ordering::SeqCst)) {
            Some([.., winit]) => unsafe { std::mem::transmute::<objc2::runtime::Imp, SelectedRange>(*winit)(view, name) },
            None => objc2_foundation::NSRange::new(0, 0),
        }
    }

    /// A previewed page that has the keyboard swallows every shortcut, so a ⌘ chord that is not an
    /// editing one hands the keyboard back to Leo before it is delivered.
    pub fn watch_page_keys() {
        use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags};
        static INSTALL: std::sync::Once = std::sync::Once::new();
        let Some(_mtm) = MainThreadMarker::new() else { return };
        INSTALL.call_once(|| {
            let handler = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| {
                // AppKit calls the monitor on the main thread with a live event.
                unsafe {
                    let key = event.as_ref();
                    if key.modifierFlags().contains(NSEventModifierFlags::NSEventModifierFlagCommand)
                        && !key.charactersIgnoringModifiers().is_some_and(|key| ["a", "c", "v", "x", "z"].contains(&key.to_string().as_str()))
                        && let Some(window) = MainThreadMarker::new().and_then(|mtm| key.window(mtm))
                        && window.firstResponder().is_some_and(|first| first.is_kind_of::<objc2_web_kit::WKWebView>())
                    {
                        let content = window.contentView();
                        window.makeFirstResponder(content.as_deref().map(|view| &**view));
                    }
                }
                event.as_ptr()
            });
            std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) });
        });
    }

    pub fn choose_file(kinds: &[&str], on: impl Fn(std::path::PathBuf) + 'static) {
        use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
        let Some(mtm) = MainThreadMarker::new() else { return };
        let kinds = objc2_foundation::NSArray::from_vec(kinds.iter().map(|kind| NSString::from_str(kind)).collect());
        unsafe {
            let panel = NSOpenPanel::openPanel(mtm);
            #[allow(deprecated)]
            panel.setAllowedFileTypes(Some(&kinds));
            let chosen = panel.clone();
            let handler = block2::RcBlock::new(move |answer: NSModalResponse| {
                if answer == NSModalResponseOK
                    && let Some(path) = chosen.URL().and_then(|url| url.path())
                {
                    on(path.to_string().into());
                }
            });
            panel.beginWithCompletionHandler(&handler);
        }
    }

    pub fn watch_clicks(on: impl Fn() + 'static) {
        use objc2_app_kit::{NSEvent, NSEventMask};
        static INSTALL: std::sync::Once = std::sync::Once::new();
        let Some(_mtm) = MainThreadMarker::new() else { return };
        INSTALL.call_once(|| {
            let handler = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| {
                on();
                event.as_ptr()
            });
            std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &handler) });
        });
    }

    /// Move the traffic lights into leo's 52px top bar, as leo notes does (Tauri's
    /// traffic_light_position): grow the title bar container, then place the three buttons.
    pub fn place_traffic_lights(x: f64, y: f64) {
        if let Some(win) = main_window() {
            place_lights(&win, x, y);
        }
    }

    fn place_lights(win: &NSWindow, x: f64, y: f64) {
        use objc2_app_kit::NSWindowButton;
        let buttons = [NSWindowButton::NSWindowCloseButton, NSWindowButton::NSWindowMiniaturizeButton, NSWindowButton::NSWindowZoomButton]
            .map(|b| win.standardWindowButton(b));
        let [Some(close), Some(mini), Some(zoom)] = buttons else { return };
        unsafe {
            // Only the classic layout (button in NSTitlebarView in NSTitlebarContainerView) can be moved
            // safely; elsewhere the buttons would draw outside the area macOS hit-tests and stop responding.
            let named = |v: &objc2_app_kit::NSView, name: &str| v.class().name() == name;
            let Some(titlebar) = close.superview().filter(|v| named(v, "NSTitlebarView")) else { return };
            let Some(container) = titlebar.superview().filter(|v| named(v, "NSTitlebarContainerView")) else { return };
            let height = close.frame().size.height + y;
            let mut bar = container.frame();
            let top = win.frame().size.height - height;
            if (bar.size.height - height).abs() > 0.5 || (bar.origin.y - top).abs() > 0.5 {
                bar.size.height = height;
                bar.origin.y = top;
                container.setFrame(bar);
            }
            let gap = mini.frame().origin.x - close.frame().origin.x;
            for (i, b) in [close, mini, zoom].iter().enumerate() {
                let mut origin = b.frame().origin;
                if (origin.x - (x + i as f64 * gap)).abs() > 0.5 {
                    origin.x = x + i as f64 * gap;
                    b.setFrameOrigin(origin);
                }
            }
        }
    }

    /// Scripted runs: show the window on every Space, over full-screen apps, without activating leo,
    /// because AppKit stops drawing a window nobody can see.
    pub fn show_for_tests() {
        use objc2_app_kit::NSWindowCollectionBehavior as B;
        let Some(win) = main_window() else { return };
        unsafe {
            win.setCollectionBehavior(B::CanJoinAllSpaces | B::FullScreenAuxiliary);
            // NSFloatingWindowLevel: stays above other apps' windows, so it keeps painting.
            win.setLevel(3);
            win.orderFrontRegardless();
        }
    }

    /// CoreGraphics id of leo's window, for `screencapture -l` in tests.
    pub fn window_number() -> Option<isize> {
        let win = main_window()?;
        Some(unsafe { win.windowNumber() })
    }

    pub fn mouse_in_window() -> Option<(f32, f32)> {
        let win = main_window()?;
        let (at, content) = (unsafe { win.mouseLocationOutsideOfEventStream() }, win.contentView()?.frame());
        Some(((at.x - content.origin.x) as f32, (content.origin.y + content.size.height - at.y) as f32))
    }

    pub fn set_badge(label: Option<&str>) {
        if let Some(mtm) = MainThreadMarker::new() {
            let tile = unsafe { NSApplication::sharedApplication(mtm).dockTile() };
            let s = label.map(NSString::from_str);
            unsafe { tile.setBadgeLabel(s.as_deref()) };
        }
    }

    objc2::declare_class!(
        struct PreviewGuard;

        unsafe impl ClassType for PreviewGuard {
            type Super = objc2_foundation::NSObject;
            type Mutability = objc2::mutability::MainThreadOnly;
            const NAME: &'static str = "LeoPreviewGuard";
        }

        impl DeclaredClass for PreviewGuard {}

        unsafe impl NSObjectProtocol for PreviewGuard {}

        unsafe impl WKNavigationDelegate for PreviewGuard {
            #[method(webView:decidePolicyForNavigationAction:decisionHandler:)]
            unsafe fn decide(
                &self,
                _view: &objc2_web_kit::WKWebView,
                action: &objc2_web_kit::WKNavigationAction,
                answer: &block2::Block<dyn Fn(objc2_web_kit::WKNavigationActionPolicy)>,
            ) {
                use objc2_web_kit::WKNavigationActionPolicy as Policy;
                let scheme = unsafe { action.request().URL().and_then(|url| url.scheme()) };
                let web = scheme.is_some_and(|scheme| super::stays_in_the_page(&scheme.to_string()));
                answer.call((if web { Policy::Allow } else { Policy::Cancel },));
            }
        }
    );

    pub struct WebView {
        view: objc2::rc::Retained<objc2_web_kit::WKWebView>,
        _guard: objc2::rc::Retained<PreviewGuard>,
        shown: bool,
        // WebKit frees a named world nothing holds, and the script's picks and listeners go with it.
        world: objc2::rc::Retained<objc2_web_kit::WKContentWorld>,
    }

    impl WebView {
        pub fn url(url: &str) -> Option<Self> {
            let url = unsafe { objc2_foundation::NSURL::URLWithString(&NSString::from_str(url)) }?;
            let web = Self::attach()?;
            unsafe { web.view.loadRequest(&objc2_foundation::NSURLRequest::requestWithURL(&url)) };
            Some(web)
        }

        pub fn file(path: &std::path::Path) -> Option<Self> {
            let file = unsafe { objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?)) };
            let folder = unsafe { objc2_foundation::NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path.parent()?.to_str()?), true) };
            let web = Self::attach()?;
            unsafe { web.view.loadFileURL_allowingReadAccessToURL(&file, &folder) };
            Some(web)
        }

        fn attach() -> Option<Self> {
            use objc2_web_kit::{WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};
            let mtm = MainThreadMarker::new()?;
            let window = main_window()?;
            let content = window.contentView()?;
            let guard = mtm.alloc::<PreviewGuard>().set_ivars(());
            let guard: objc2::rc::Retained<PreviewGuard> = unsafe { objc2::msg_send_id![super(guard), init] };
            let view = unsafe {
                let configuration = WKWebViewConfiguration::new();
                configuration.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore());
                WKWebView::initWithFrame_configuration(mtm.alloc(), NSRect::ZERO, &configuration)
            };
            unsafe { view.setNavigationDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*guard))) };
            view.setHidden(true);
            unsafe { content.addSubview(&view) };
            let world = unsafe { objc2_web_kit::WKContentWorld::worldWithName(&NSString::from_str("leo-point")) };
            Some(Self { view, _guard: guard, shown: false, world })
        }

        pub fn focused(&self) -> bool {
            let first = self.view.window().and_then(|window| window.firstResponder());
            let own: &objc2_app_kit::NSResponder = &self.view;
            first.is_some_and(|first| std::ptr::eq(&*first, own))
        }

        pub fn release_focus(&self) {
            if let Some(window) = self.view.window() {
                let content = window.contentView();
                window.makeFirstResponder(content.as_deref().map(|view| &**view));
            }
        }

        /// Sizes the view, and shows it unless `show` is off.
        pub fn place(&mut self, rect: [f32; 4], show: bool) {
            let Some(content) = (unsafe { self.view.superview() }) else { return };
            let [left, top, width, height] = rect.map(f64::from);
            let y = if content.isFlipped() { top } else { content.bounds().size.height - top - height };
            let frame = NSRect::new(NSPoint::new(left, y), NSSize::new(width, height));
            unsafe { self.view.setFrame(frame) };
            if show {
                self.view.setHidden(false);
                self.shown = true;
            } else {
                self.hide();
            }
        }

        pub fn zoom(&self, factor: f64) {
            let _: () = unsafe { objc2::msg_send![&*self.view, setPageZoom: factor] };
        }

        pub fn hide(&mut self) {
            if !std::mem::take(&mut self.shown) {
                return;
            }
            if self.focused() {
                self.release_focus();
            }
            self.view.setHidden(true);
        }

        pub fn loading(&self) -> bool {
            unsafe { self.view.isLoading() }
        }

        pub fn failed(&self) -> bool {
            !self.loading() && unsafe { self.view.URL() }.is_none()
        }

        pub fn address(&self) -> Option<String> {
            let url = unsafe { self.view.URL().and_then(|url| url.absoluteString()) };
            url.map(|url| url.to_string())
        }

        pub fn snapshot(&self, shot: super::Shot) {
            let done = block2::RcBlock::new(move |image: *mut objc2_app_kit::NSImage, _error: *mut objc2_foundation::NSError| {
                let tiff = unsafe { image.as_ref().and_then(|image| image.TIFFRepresentation()) };
                *shot.borrow_mut() = Some(tiff.map(|data| data.bytes().to_vec()));
            });
            unsafe { self.view.takeSnapshotWithConfiguration_completionHandler(None, &done) };
        }

        /// Runs in a world of its own, which the page's scripts cannot see, call or answer for.
        pub fn run(&self, script: &str, answers: std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
            use objc2::runtime::AnyObject;
            // Every call is answered, empty on failure, so the caller knows it is no longer in flight.
            let done = block2::RcBlock::new(move |value: *mut AnyObject, _error: *mut objc2_foundation::NSError| {
                // WebKit calls back on the main thread with a live object or null.
                let text = unsafe { value.as_ref() }.filter(|value| unsafe { objc2::msg_send![*value, isKindOfClass: NSString::class()] });
                let text = text.map(|value| unsafe { &*(value as *const AnyObject).cast::<NSString>() }.to_string());
                answers.borrow_mut().push(text.unwrap_or_default());
            });
            unsafe {
                self.view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&NSString::from_str(script), None, &self.world, Some(&done));
            }
        }
    }

    impl Drop for WebView {
        fn drop(&mut self) {
            self.hide();
            unsafe { self.view.removeFromSuperview() };
        }
    }

    const UN_BANNER: usize = 1 << 4;

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    objc2::declare_class!(
        struct NotificationClicks;

        unsafe impl ClassType for NotificationClicks {
            type Super = objc2_foundation::NSObject;
            type Mutability = objc2::mutability::InteriorMutable;
            const NAME: &'static str = "LeoNotificationClicks";
        }

        impl DeclaredClass for NotificationClicks {
            type Ivars = Box<dyn Fn(String) + Send + Sync>;
        }

        unsafe impl NotificationClicks {
            #[method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:)]
            unsafe fn clicked(&self, _center: &objc2::runtime::AnyObject, response: &objc2::runtime::AnyObject, done: &block2::Block<dyn Fn()>) {
                use objc2::rc::Retained;
                use objc2::runtime::AnyObject;
                use objc2::msg_send_id;
                let id: Retained<NSString> = unsafe {
                    let notification: Retained<AnyObject> = msg_send_id![response, notification];
                    let request: Retained<AnyObject> = msg_send_id![&*notification, request];
                    msg_send_id![&*request, identifier]
                };
                if let Some((thread, _)) = id.to_string().split_once('/') {
                    (self.ivars())(thread.to_string());
                }
                done.call(());
            }

            #[method(userNotificationCenter:willPresentNotification:withCompletionHandler:)]
            unsafe fn arriving(&self, _center: &objc2::runtime::AnyObject, notification: &objc2::runtime::AnyObject, show: &block2::Block<dyn Fn(usize)>) {
                use objc2::rc::Retained;
                use objc2::runtime::AnyObject;
                use objc2::msg_send_id;
                let id: Retained<NSString> = unsafe {
                    let request: Retained<AnyObject> = msg_send_id![notification, request];
                    msg_send_id![&*request, identifier]
                };
                let test = id.to_string().split_once('/').is_some_and(|(thread, _)| thread == super::TEST_ALERT);
                show.call((if test { UN_BANNER } else { 0 },));
            }
        }
    );

    fn notification_center() -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2::{class, msg_send_id};
        unsafe {
            let bundle: Retained<AnyObject> = msg_send_id![class!(NSBundle), mainBundle];
            let bundled: Option<Retained<NSString>> = msg_send_id![&*bundle, bundleIdentifier];
            bundled?;
            Some(msg_send_id![AnyClass::get("UNUserNotificationCenter")?, currentNotificationCenter])
        }
    }

    /// Install before the app finishes launching, or the click that launched Leo is lost.
    pub fn watch_notification_clicks(on: impl Fn(String) + Send + Sync + 'static) {
        let Some(center) = notification_center() else { return };
        let clicks = NotificationClicks::alloc().set_ivars(Box::new(on));
        let clicks: objc2::rc::Retained<NotificationClicks> = unsafe { objc2::msg_send_id![super(clicks), init] };
        let _: () = unsafe { objc2::msg_send![&*center, setDelegate: &*clicks] };
        // The center holds its delegate weakly.
        std::mem::forget(clicks);
    }

    static DENIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The person can change the permission in System Settings, so read it again after they come back.
    pub fn recheck_notifications() {
        ASKED.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    unsafe fn ask(center: &objc2::rc::Retained<objc2::runtime::AnyObject>, then_post: Option<objc2::rc::Retained<objc2::runtime::AnyObject>>) {
        use objc2::msg_send;
        use objc2::runtime::{AnyObject, Bool};
        ASKED.store(true, std::sync::atomic::Ordering::SeqCst);
        let poster = center.clone();
        let done = block2::RcBlock::new(move |granted: Bool, _: *mut AnyObject| {
            DENIED.store(!granted.as_bool(), std::sync::atomic::Ordering::SeqCst);
            if let Some(request) = &then_post
                && granted.as_bool()
            {
                let none = std::ptr::null::<block2::Block<dyn Fn(*mut AnyObject)>>();
                let _: () = unsafe { msg_send![&*poster, addNotificationRequest: &**request, withCompletionHandler: none] };
            }
        });
        // UNAuthorizationOptionSound | UNAuthorizationOptionAlert
        let _: () = unsafe { msg_send![&**center, requestAuthorizationWithOptions: 6usize, completionHandler: &*done] };
    }

    pub fn notifications_denied() -> bool {
        if let Some(center) = notification_center()
            && !ASKED.load(std::sync::atomic::Ordering::SeqCst)
        {
            unsafe { ask(&center, None) };
        }
        DENIED.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A notification posted by Leo Code itself, so clicking it opens `thread`. False outside the app
    /// bundle (`cargo run`), so the caller falls back. In the app, macOS drops it if the person said no.
    pub fn notify(thread: Option<&str>, title: &str, body: &str) -> bool {
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2::{msg_send, msg_send_id};

        unsafe {
            let (Some(center), Some(content), Some(request)) = (
                notification_center(),
                AnyClass::get("UNMutableNotificationContent"),
                AnyClass::get("UNNotificationRequest"),
            ) else {
                return false;
            };
            let content: Retained<AnyObject> = msg_send_id![content, new];
            let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
            let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
            let id = NSString::from_str(&match thread {
                Some(thread) => format!("{thread}/{}", uuid::Uuid::new_v4()),
                None => uuid::Uuid::new_v4().to_string(),
            });
            let request: Retained<AnyObject> =
                msg_send_id![request, requestWithIdentifier: &*id, content: &*content, trigger: std::ptr::null::<AnyObject>()];
            ask(&center, Some(request));
        }
        true
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub struct WebView;
    impl WebView {
        pub fn url(_: &str) -> Option<Self> {
            None
        }
        pub fn file(_: &std::path::Path) -> Option<Self> {
            None
        }
        pub fn place(&mut self, _: [f32; 4], _: bool) {}
        pub fn zoom(&self, _: f64) {}
        pub fn hide(&mut self) {}
        pub fn focused(&self) -> bool {
            false
        }
        pub fn release_focus(&self) {}
        pub fn loading(&self) -> bool {
            false
        }
        pub fn failed(&self) -> bool {
            false
        }
        pub fn snapshot(&self, shot: super::Shot) {
            *shot.borrow_mut() = Some(None);
        }
    }

    pub fn check_spelling(_: &str, _: impl Fn(&[(usize, usize)]) + Send + Sync + 'static) {}
    pub fn spelling_guesses(_: &str) -> Vec<String> {
        vec![]
    }
    pub fn learn_spelling(_: &str) {}
    pub fn hide_app() {}
    pub fn screens() -> Vec<[f64; 4]> {
        vec![]
    }
    pub fn minimize() {}
    pub fn ready_for_popout() {}
    pub fn dress_popout(_: bool, _: f64, _: f64, _: [u8; 3]) {}
    pub fn app_icon(_path: &str) -> Option<Vec<u8>> {
        None
    }
    pub fn png(_tiff: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub fn default_app(_file: &std::path::Path) -> Option<std::path::PathBuf> {
        None
    }
    pub fn default_browser() -> Option<std::path::PathBuf> {
        None
    }
    pub fn clear_native_quit_shortcut() {}
    pub fn watch_quit(_: impl Fn() -> bool + Send + Sync + 'static) {}
    pub fn come_forward() {}
    pub fn watch_hot_keys(_: impl Fn(u32) + Send + Sync + 'static) {}
    pub fn hold_hot_key(_: usize, keys: Option<(u32, u32)>) -> bool {
        keys.is_none()
    }
    pub fn front_window() -> Result<u32, &'static str> {
        Err("No window in front")
    }
    pub fn watch_paste(_: impl Fn(super::Pasted) -> bool + 'static) {}
    pub fn choose_file(_: &[&str], _: impl Fn(std::path::PathBuf) + 'static) {}
    pub fn watch_clicks(_: impl Fn() + 'static) {}
    pub fn watch_page_keys() {}
    pub fn accept_direct_text() {}
    pub fn place_traffic_lights(_: f64, _: f64) {}
    pub fn show_for_tests() {}
    pub fn window_number() -> Option<isize> {
        None
    }
    pub fn mouse_in_window() -> Option<(f32, f32)> {
        None
    }
    pub fn set_badge(_: Option<&str>) {}
    pub fn watch_notification_clicks(_: impl Fn(String) + Send + Sync + 'static) {}
    pub fn notify(_: Option<&str>, _: &str, _: &str) -> bool {
        false
    }
    pub fn notifications_denied() -> bool {
        false
    }
    pub fn recheck_notifications() {}
}

fn stays_in_the_page(scheme: &str) -> bool {
    ["http", "https", "about", "data", "blob", "file"].iter().any(|allowed| scheme.eq_ignore_ascii_case(allowed))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn direct_text(text: &str, replaces: usize) -> Option<String> {
    match text.chars().next()? {
        _ if replaces > 0 => None,
        '\n' => Some(format!(" {text}")),
        first => (!first.is_control()).then(|| text.to_string()),
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct OnScreen {
    id: u32,
    pid: i32,
    layer: i32,
    alpha: f64,
    size: (f64, f64),
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn front_of(windows: impl IntoIterator<Item = OnScreen>, app: i32) -> Option<u32> {
    let real = |w: &OnScreen| w.pid == app && w.layer == 0 && w.alpha > 0.0 && w.size.0 >= 100.0 && w.size.1 >= 120.0;
    windows.into_iter().find(real).map(|w| w.id)
}

pub type Shot = std::rc::Rc<std::cell::RefCell<Option<Option<Vec<u8>>>>>;

pub const TEST_ALERT: &str = "test-alert";

/// What a Cmd+V carried that egui does not deliver.
pub enum Pasted {
    Image(Vec<u8>),
    File(std::path::PathBuf),
}

pub use imp::*;

#[cfg(test)]
mod tests {
    #[test]
    fn a_previewed_page_cannot_hand_a_link_to_another_app() {
        for scheme in ["http", "HTTPS", "about", "data", "blob", "file"] {
            assert!(super::stays_in_the_page(scheme), "{scheme}");
        }
        for scheme in ["mailto", "tel", "vscode", "x-apple.systempreferences", "javascript", ""] {
            assert!(!super::stays_in_the_page(scheme), "{scheme}");
        }
    }

    #[test]
    fn the_picture_is_of_the_front_apps_first_real_window() {
        let windows = || {
            [
                (1, 7, 25, 1.0, (400.0, 300.0)),
                (2, 50, 0, 1.0, (1200.0, 800.0)),
                (3, 7, 0, 0.0, (1200.0, 800.0)),
                (4, 7, 0, 1.0, (1440.0, 52.0)),
                (5, 7, 0, 1.0, (1440.0, 848.0)),
                (6, 7, 0, 1.0, (900.0, 600.0)),
            ]
            .map(|(id, pid, layer, alpha, size)| super::OnScreen { id, pid, layer, alpha, size })
        };
        assert_eq!(super::front_of(windows(), 7), Some(5));
        assert_eq!(super::front_of(windows(), 50), Some(2));
        assert_eq!(super::front_of(windows(), 9), None);
    }

    #[test]
    fn text_from_macos_is_taken_unless_it_is_a_control_key_or_rewrites_what_is_there() {
        assert_eq!(super::direct_text("Also keep it open", 0).as_deref(), Some("Also keep it open"));
        assert_eq!(super::direct_text("👍🏽", 0).as_deref(), Some("👍🏽"));
        assert_eq!(super::direct_text("one\ntwo", 0).as_deref(), Some("one\ntwo"));
        assert_eq!(super::direct_text("\n", 0).as_deref(), Some(" \n"), "egui drops a line break that arrives alone");
        for (text, replaces) in [("", 0), ("\u{1b}", 0), ("\u{7f}", 0), ("\r", 0), ("é", 1)] {
            assert_eq!(super::direct_text(text, replaces), None, "{text:?}");
        }
    }
}
