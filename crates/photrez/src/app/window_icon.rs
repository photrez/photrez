#[cfg_attr(test, allow(dead_code))]
pub(crate) fn apply_main_window_icon() {
    #[cfg(not(test))]
    imp::apply_main_window_icon();
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::super::win_resource;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, LR_DEFAULTCOLOR};

    const ICON_RESOURCE_VERSION: u32 = 0x0003_0000;

    pub(super) fn create_icon_from_ico(ico_bytes: &[u8], target_px: u32) -> Option<isize> {
        let entries = win_resource::parse_ico(ico_bytes).ok()?;
        let entry = win_resource::select_icon_entry(&entries, target_px)?;
        let size_px = i32::try_from(target_px).ok()?;
        let byte_len = u32::try_from(entry.data.len()).ok()?;
        // SAFETY: `entry.data` is a valid slice from `ico_bytes` for the duration of the call.
        let handle = unsafe {
            CreateIconFromResourceEx(
                entry.data.as_ptr(),
                byte_len,
                1,
                ICON_RESOURCE_VERSION,
                size_px,
                size_px,
                LR_DEFAULTCOLOR,
            )
        };
        (handle != 0).then_some(handle)
    }

    #[cfg(not(test))]
    pub(super) fn apply_main_window_icon() {
        use std::sync::OnceLock;
        use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumThreadWindows, GWL_EXSTYLE, GWL_STYLE, GetSystemMetrics, GetWindowLongW, ICON_BIG,
            ICON_SMALL, IMAGE_ICON, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
            SendMessageW, WM_SETICON, WS_EX_TOOLWINDOW, WS_SYSMENU,
        };

        const APP_ICON_ID: usize = 1;
        const ICON_ICO: &[u8] = include_bytes!("../../assets/icons/icon.ico");
        static CACHED_BIG_ICON: OnceLock<isize> = OnceLock::new();
        static CACHED_SMALL_ICON: OnceLock<isize> = OnceLock::new();

        unsafe extern "system" fn find_main_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: Win32 passes a live HWND and the caller's `&mut HWND` in `lparam`.
            let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            // SAFETY: same live HWND from EnumThreadWindows.
            let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
            if (ex_style & WS_EX_TOOLWINDOW) == 0 && (style & WS_SYSMENU) != 0 {
                let target = lparam as *mut HWND;
                // SAFETY: `target` points to `found` on `apply_main_window_icon`'s stack frame.
                unsafe {
                    *target = hwnd;
                }
                return 0;
            }
            1
        }

        fn load_resource_icon(width: i32, height: i32) -> Option<isize> {
            // SAFETY: null module name returns the current executable's HMODULE.
            let module = unsafe { GetModuleHandleW(std::ptr::null()) };
            if module == 0 {
                return None;
            }
            // Use LR_DEFAULTCOLOR (not LR_SHARED) so big and small requests do not alias one cached size.
            // SAFETY: `APP_ICON_ID` is a valid MAKEINTRESOURCEW integer ID; caller caches the handle once.
            let handle = unsafe {
                LoadImageW(
                    module,
                    APP_ICON_ID as *const u16,
                    IMAGE_ICON,
                    width,
                    height,
                    LR_DEFAULTCOLOR,
                )
            };
            (handle != 0).then_some(handle)
        }

        fn resolve_icon(width: i32, height: i32, slot: &OnceLock<isize>) -> Option<isize> {
            let cached = *slot.get_or_init(|| {
                let target_px = width.max(height).max(16) as u32;
                load_resource_icon(width, height)
                    .or_else(|| create_icon_from_ico(ICON_ICO, target_px))
                    .unwrap_or(0)
            });
            (cached != 0).then_some(cached)
        }

        let mut hwnd: HWND = 0;
        // SAFETY: enumerating the current UI thread's windows with a valid stack pointer in lparam.
        unsafe {
            EnumThreadWindows(
                GetCurrentThreadId(),
                Some(find_main_window),
                (&mut hwnd as *mut HWND) as LPARAM,
            );
        }
        if hwnd == 0 {
            return;
        }

        // SAFETY: GetSystemMetrics takes constant metric IDs with no pointer arguments.
        let big_w = unsafe { GetSystemMetrics(SM_CXICON) }.max(32);
        // SAFETY: GetSystemMetrics takes constant metric IDs with no pointer arguments.
        let big_h = unsafe { GetSystemMetrics(SM_CYICON) }.max(32);
        // SAFETY: GetSystemMetrics takes constant metric IDs with no pointer arguments.
        let small_w = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        // SAFETY: GetSystemMetrics takes constant metric IDs with no pointer arguments.
        let small_h = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);

        if let Some(big_icon) = resolve_icon(big_w, big_h, &CACHED_BIG_ICON) {
            // SAFETY: `hwnd` is a live top-level window on this thread and `big_icon` is a valid HICON.
            unsafe {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, big_icon as LPARAM);
            }
        }
        if let Some(small_icon) = resolve_icon(small_w, small_h, &CACHED_SMALL_ICON) {
            // SAFETY: `hwnd` is a live top-level window on this thread and `small_icon` is a valid HICON.
            unsafe {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, small_icon as LPARAM);
            }
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
#[allow(unsafe_code)]
mod imp {
    use core::ffi::c_void;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    const ICON_PNG: &[u8] = include_bytes!("../../assets/icons/icon.png");

    pub(super) fn apply_main_window_icon() {
        // SAFETY: runs on the AppKit main thread inside `open_window`; `ICON_PNG` is static.
        unsafe {
            let data: *mut AnyObject = msg_send![
                class!(NSData),
                dataWithBytes: ICON_PNG.as_ptr().cast::<c_void>(),
                length: ICON_PNG.len()
            ];
            if data.is_null() {
                return;
            }
            let alloc: *mut AnyObject = msg_send![class!(NSImage), alloc];
            let image: *mut AnyObject = msg_send![alloc, initWithData: data];
            if image.is_null() {
                return;
            }
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            if !app.is_null() {
                let _: () = msg_send![app, setApplicationIconImage: image];
            }
            let _: () = msg_send![image, release];
        }
    }
}

#[cfg(all(not(any(windows, target_os = "macos")), not(test)))]
mod imp {
    pub(super) fn apply_main_window_icon() {}
}

#[cfg(all(windows, test))]
#[allow(unsafe_code)]
mod tests {
    use super::imp::create_icon_from_ico;
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;

    const ICON_ICO: &[u8] = include_bytes!("../../assets/icons/icon.ico");

    #[test]
    fn create_icon_from_ico_builds_and_destroys_hicon_cleanly() {
        for size_px in [16u32, 32u32] {
            let icon = create_icon_from_ico(ICON_ICO, size_px)
                .expect("fallback icon handle must be created from icon.ico");
            assert_ne!(icon, 0);
            // SAFETY: `icon` is an unshared HICON created by `create_icon_from_ico`.
            let destroyed = unsafe { DestroyIcon(icon) };
            assert_ne!(
                destroyed, 0,
                "DestroyIcon must release fallback HICON cleanly"
            );
        }
    }
}
