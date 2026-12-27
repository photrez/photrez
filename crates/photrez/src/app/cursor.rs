//! The native hover cursor. Windows gets an OS-drawn rotate direction cursor
//! and can hide the system pointer while the painted brush ring is the
//! pointer; the other platforms keep the painted sprite because their
//! backends do not expose custom cursor images. The hover and press geometry
//! share one adaptive band, and leaving a hover releases the custom cursor at
//! once.

#![allow(clippy::missing_const_for_thread_local)] // Clippy 1.98 still flags const { ... } thread_local initializers
#![allow(unsafe_code)] // SAFETY: Win32 cursor resource creation and SetCursor only; the resource buffer is static and aligned.

#[cfg(test)]
use std::cell::Cell;

#[cfg(windows)]
mod imp {
    use std::cell::Cell;
    use std::sync::{Mutex, OnceLock};

    #[cfg(not(test))]
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
    #[cfg(not(test))]
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    #[cfg(not(test))]
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GA_ROOTOWNER, GWLP_WNDPROC, GetAncestor, GetCursorPos,
        GetWindowThreadProcessId, SetWindowLongPtrW, WindowFromPoint,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyCursor, HCURSOR, HTCLIENT, IDC_ARROW, LR_DEFAULTCOLOR,
        LoadCursorW, SetCursor, WM_SETCURSOR,
    };

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut core::ffi::c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as usize as isize;
    const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
    const DEFAULT_CURSOR_BASE_SIZE: u32 = 32;
    #[cfg(not(test))]
    const WM_GPUI_CURSOR_STYLE_CHANGED: u32 = 0x0400 + 1;

    /// RT_CURSOR records (hotspot 32, 32; 64x64 32bpp DIB scaled to DPI/CursorBaseSize).
    const DIRECTIONS: usize = 16;
    const RECORD_LEN: usize = 16_940;
    const RESOURCE_LEN: usize = DIRECTIONS * RECORD_LEN;
    #[repr(align(8))]
    struct Aligned([u8; RESOURCE_LEN]);
    static RESOURCE: Aligned = Aligned(*include_bytes!(
        "../../assets/cursors/rotate_directions.curres"
    ));
    const _: () = assert!(
        include_bytes!("../../assets/cursors/rotate_directions.curres").len() == RESOURCE_LEN
    );

    struct ScaledCursors<const N: usize> {
        size: i32,
        handles: [Option<HCURSOR>; N],
    }

    static CURSOR_BASE_SIZE: OnceLock<u32> = OnceLock::new();
    static CURSORS: Mutex<Option<ScaledCursors<DIRECTIONS>>> = Mutex::new(None);
    static RETIRED: Mutex<Vec<HCURSOR>> = Mutex::new(Vec::new());
    static ARROW: OnceLock<Option<HCURSOR>> = OnceLock::new();

    /// RT_CURSOR resources for the eyedropper, bucket, move, clone, and gradient tool icons.
    const TOOL_COUNT: usize = super::BITMAP_TOOL_COUNT;
    const TOOL_RESOURCE_LEN: usize = TOOL_COUNT * RECORD_LEN;
    #[repr(align(8))]
    struct ToolAligned([u8; TOOL_RESOURCE_LEN]);
    static TOOL_RESOURCE: ToolAligned =
        ToolAligned(*include_bytes!("../../assets/cursors/tool_cursors.curres"));
    const _: () = assert!(
        include_bytes!("../../assets/cursors/tool_cursors.curres").len() == TOOL_RESOURCE_LEN
    );

    #[cfg(not(test))]
    static TOOL_CURSORS: Mutex<Option<ScaledCursors<TOOL_COUNT>>> = Mutex::new(None);

    /// Which window cursor the subclass owns. The modes are exclusive: a tool
    /// shows its rotate cursor, its tool icon, or the brush's hidden pointer.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Default,
        Rotate,
        Hidden,
        Tool(u8),
    }

    thread_local! {
        static MODE: Cell<Mode> = const { Cell::new(Mode::Default) };
        static DIRECTION: Cell<u8> = const { Cell::new(0) };
        static CANVAS_RECT: Cell<Option<(f32, f32, f32, f32)>> = const { Cell::new(None) };
        static CANVAS_CAPTURE: Cell<bool> = const { Cell::new(false) };
        static WINDOW_SCALE: Cell<f32> = const { Cell::new(1.0) };
    }

    fn read_cursor_base_size() -> u32 {
        let subkey: Vec<u16> = "Control Panel\\Cursors\0".encode_utf16().collect();
        let value: Vec<u16> = "CursorBaseSize\0".encode_utf16().collect();
        let mut data: u32 = 0;
        let mut data_size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut data_size,
            )
        };
        if status == 0 && (32..=128).contains(&data) {
            data
        } else {
            DEFAULT_CURSOR_BASE_SIZE
        }
    }

    pub(super) fn target_cursor_size(base_size: u32, scale: f32) -> i32 {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        (base_size as f32 * scale).round().clamp(32.0, 128.0) as i32
    }

    fn active_target_size() -> i32 {
        let base = *CURSOR_BASE_SIZE.get_or_init(read_cursor_base_size);
        target_cursor_size(base, WINDOW_SCALE.with(Cell::get))
    }

    /// Store the canvas rect in physical client pixels for the native subclass.
    pub(super) fn set_canvas_rect(
        bounds: Option<(f32, f32, f32, f32)>,
        capture_active: bool,
        scale: f32,
    ) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        WINDOW_SCALE.with(|cell| cell.set(scale));
        CANVAS_RECT.with(|cell| {
            cell.set(bounds.map(|(x, y, w, h)| (x * scale, y * scale, w * scale, h * scale)));
        });
        CANVAS_CAPTURE.with(|cell| cell.set(capture_active));
    }

    #[cfg(not(test))]
    fn pointer_over_canvas(hwnd: isize) -> bool {
        if CANVAS_CAPTURE.with(Cell::get) {
            return true;
        }
        let Some(rect) = CANVAS_RECT.with(Cell::get) else {
            return false;
        };
        let mut cursor = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return false;
        }
        if unsafe { ScreenToClient(hwnd, &mut cursor) } == 0 {
            return false;
        }
        super::canvas_rect_contains(rect, (cursor.x as f32, cursor.y as f32))
    }

    fn build_all(target_size: i32) -> [Option<HCURSOR>; DIRECTIONS] {
        std::array::from_fn(|index| {
            let start = index * RECORD_LEN;
            let handle = unsafe {
                CreateIconFromResourceEx(
                    RESOURCE.0[start..].as_ptr(),
                    RECORD_LEN as u32,
                    0,
                    0x0003_0000,
                    target_size,
                    target_size,
                    LR_DEFAULTCOLOR,
                )
            };
            (handle != 0).then_some(handle as HCURSOR)
        })
    }

    #[cfg(test)]
    pub(super) fn build_for_test(target_size: i32) -> [Option<HCURSOR>; DIRECTIONS] {
        build_all(target_size)
    }

    fn build_tools(target_size: i32) -> [Option<HCURSOR>; TOOL_COUNT] {
        std::array::from_fn(|index| {
            let start = index * RECORD_LEN;
            let handle = unsafe {
                CreateIconFromResourceEx(
                    TOOL_RESOURCE.0[start..].as_ptr(),
                    RECORD_LEN as u32,
                    0,
                    0x0003_0000,
                    target_size,
                    target_size,
                    LR_DEFAULTCOLOR,
                )
            };
            (handle != 0).then_some(handle as HCURSOR)
        })
    }

    #[cfg(test)]
    pub(super) fn build_tools_for_test(target_size: i32) -> [Option<HCURSOR>; TOOL_COUNT] {
        build_tools(target_size)
    }

    fn get_or_build<const N: usize>(
        cache: &Mutex<Option<ScaledCursors<N>>>,
        index: usize,
        build: impl FnOnce(i32) -> [Option<HCURSOR>; N],
    ) -> Option<HCURSOR> {
        let target_size = active_target_size();
        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let needs_build = guard
            .as_ref()
            .is_none_or(|cached| cached.size != target_size);
        if needs_build {
            let next = ScaledCursors {
                size: target_size,
                handles: build(target_size),
            };
            if let Some(previous) = guard.replace(next) {
                RETIRED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend(previous.handles.into_iter().flatten());
            }
        }
        guard.as_ref().and_then(|cached| cached.handles[index])
    }

    fn destroy_retired() {
        let retired = std::mem::take(
            &mut *RETIRED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for handle in retired {
            unsafe {
                DestroyCursor(handle);
            }
        }
    }

    fn cursor_for(direction: u8) -> Option<HCURSOR> {
        get_or_build(
            &CURSORS,
            usize::from(direction % DIRECTIONS as u8),
            build_all,
        )
    }

    #[cfg(not(test))]
    fn tool_cursor_for(index: u8) -> Option<HCURSOR> {
        let system = match index {
            super::CURSOR_CROSSHAIR => Some(32515),   // IDC_CROSS
            super::CURSOR_IBEAM => Some(32513),       // IDC_IBEAM
            super::CURSOR_NOT_ALLOWED => Some(32648), // IDC_NO
            super::CURSOR_RESIZE_NS => Some(32645),   // IDC_SIZENS
            super::CURSOR_RESIZE_EW => Some(32644),   // IDC_SIZEWE
            super::CURSOR_RESIZE_NWSE => Some(32642), // IDC_SIZENWSE
            super::CURSOR_RESIZE_NESW => Some(32643), // IDC_SIZENESW
            _ => None,
        };
        if let Some(id) = system {
            let handle = unsafe { LoadCursorW(0, id as *const u16) };
            return (handle != 0).then_some(handle);
        }
        if usize::from(index) >= TOOL_COUNT {
            return None;
        }
        get_or_build(&TOOL_CURSORS, usize::from(index), build_tools)
    }

    fn restore_arrow() {
        if let Some(arrow) = *ARROW.get_or_init(|| {
            let arrow = unsafe { LoadCursorW(0, IDC_ARROW) };
            (arrow != 0).then_some(arrow)
        }) {
            unsafe {
                SetCursor(arrow);
            }
            destroy_retired();
        }
    }

    pub(super) fn set_rotate(active: bool, direction: u8) {
        let direction = direction % DIRECTIONS as u8;
        DIRECTION.with(|state| state.set(direction));
        if active {
            MODE.with(|state| state.set(Mode::Rotate));
            if let Some(cursor) = cursor_for(direction) {
                unsafe {
                    SetCursor(cursor);
                }
                destroy_retired();
            }
            #[cfg(not(test))]
            ensure_subclass();
        } else {
            let was_rotate = MODE.with(|state| {
                if state.get() == Mode::Rotate {
                    state.set(Mode::Default);
                    true
                } else {
                    false
                }
            });
            if was_rotate {
                // Leave the custom cursor immediately; WM_SETCURSOR for the
                // next position would otherwise keep it until the next move.
                restore_arrow();
            }
        }
    }

    /// Hide the system pointer while the painted brush ring marks it.
    pub(super) fn set_brush_hidden(active: bool) {
        if active {
            MODE.with(|state| state.set(Mode::Hidden));
            // Tests must not hide the desktop pointer.
            #[cfg(not(test))]
            unsafe {
                SetCursor(0);
            }
            #[cfg(not(test))]
            ensure_subclass();
        } else {
            let was_hidden = MODE.with(|state| {
                if state.get() == Mode::Hidden {
                    state.set(Mode::Default);
                    true
                } else {
                    false
                }
            });
            if was_hidden {
                #[cfg(not(test))]
                restore_arrow();
            }
        }
    }

    /// Swap the pointer for a tool icon while it is over the canvas.
    pub(super) fn set_tool_cursor(index: Option<u8>) {
        match index {
            Some(index) if usize::from(index) < super::CURSOR_COUNT => {
                MODE.with(|state| state.set(Mode::Tool(index)));
                #[cfg(not(test))]
                {
                    if let Some(cursor) = tool_cursor_for(index) {
                        unsafe {
                            SetCursor(cursor);
                        }
                        destroy_retired();
                    }
                    ensure_subclass();
                }
            }
            Some(_) => set_tool_cursor(None),
            None => {
                let was_tool = MODE.with(|state| {
                    if matches!(state.get(), Mode::Tool(_)) {
                        state.set(Mode::Default);
                        true
                    } else {
                        false
                    }
                });
                if was_tool {
                    #[cfg(not(test))]
                    restore_arrow();
                }
            }
        }
    }

    pub(super) fn available() -> bool {
        cursor_for(0).is_some()
    }

    pub(super) fn set_photrez_pointer_active(_active: bool) {}

    /// Whether a WM_SETCURSOR message is a hover cursor's client-area hit.
    /// The subclass claims only this message; every other message chains to
    /// GPUI's window procedure.
    pub(super) fn wants_custom(message: u32, hit_test: u32, active: bool) -> bool {
        active && message == WM_SETCURSOR && hit_test == HTCLIENT
    }

    #[cfg(not(test))]
    type WndProc = unsafe extern "system" fn(isize, u32, WPARAM, LPARAM) -> LRESULT;

    #[cfg(not(test))]
    static PREVIOUS_WNDPROC: OnceLock<WndProc> = OnceLock::new();
    #[cfg(not(test))]
    static SUBCLASSED_HWND: OnceLock<isize> = OnceLock::new();

    #[cfg(not(test))]
    fn apply_mode(mode: Mode) -> bool {
        match mode {
            Mode::Rotate => {
                if let Some(cursor) = cursor_for(DIRECTION.with(Cell::get)) {
                    unsafe {
                        SetCursor(cursor);
                    }
                    destroy_retired();
                    return true;
                }
                false
            }
            Mode::Hidden => {
                unsafe {
                    SetCursor(0);
                }
                true
            }
            Mode::Tool(index) => {
                if let Some(cursor) = tool_cursor_for(index) {
                    unsafe {
                        SetCursor(cursor);
                    }
                    destroy_retired();
                    return true;
                }
                false
            }
            Mode::Default => false,
        }
    }

    pub(super) fn reapply_active() {
        #[cfg(not(test))]
        {
            let mode = MODE.with(Cell::get);
            if mode == Mode::Default {
                return;
            }
            let Some(hwnd) = SUBCLASSED_HWND
                .get()
                .copied()
                .or_else(root_window_at_cursor)
            else {
                return;
            };
            if pointer_over_canvas(hwnd) {
                let _ = apply_mode(mode);
            }
        }
    }

    pub(super) fn install_once<T>(
        installed: &OnceLock<T>,
        install_lock: &Mutex<()>,
        install: impl FnOnce() -> Option<T>,
    ) -> bool {
        if installed.get().is_some() {
            return true;
        }
        let _guard = install_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if installed.get().is_some() {
            return true;
        }
        let Some(value) = install() else {
            return false;
        };
        installed.set(value).is_ok() || installed.get().is_some()
    }

    #[cfg(not(test))]
    unsafe extern "system" fn rotate_wndproc(
        hwnd: isize,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let hit_test = (lparam as u32) & 0xFFFF;
        let mode = MODE.with(Cell::get);
        if wants_custom(message, hit_test, mode != Mode::Default)
            && pointer_over_canvas(hwnd)
            && apply_mode(mode)
        {
            return 1;
        }
        let result = match PREVIOUS_WNDPROC.get().copied() {
            Some(previous) => unsafe {
                CallWindowProcW(Some(previous), hwnd, message, wparam, lparam)
            },
            None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        };
        if message == WM_GPUI_CURSOR_STYLE_CHANGED
            && mode != Mode::Default
            && pointer_over_canvas(hwnd)
        {
            let _ = apply_mode(mode);
        }
        result
    }

    /// The top-level same-process window under the pointer, following the owner chain.
    #[cfg(not(test))]
    pub(super) fn root_window_at_cursor() -> Option<isize> {
        let mut point = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut point) } == 0 {
            return None;
        }
        let target = unsafe { WindowFromPoint(point) };
        if target == 0 {
            return None;
        }
        let root = unsafe { GetAncestor(target, GA_ROOTOWNER) };
        if root == 0 {
            return None;
        }
        let mut process_id = 0;
        unsafe { GetWindowThreadProcessId(root, &mut process_id) };
        (process_id == std::process::id()).then_some(root)
    }

    /// Replace the app window's window procedure once. The replacement claims
    /// WM_SETCURSOR while either hover cursor is active and chains every other
    /// message to GPUI, so the policy cursor never overwrites it.
    #[cfg(not(test))]
    pub(super) fn ensure_subclass() -> bool {
        static INSTALL_LOCK: Mutex<()> = Mutex::new(());
        install_once(&PREVIOUS_WNDPROC, &INSTALL_LOCK, || {
            let root = root_window_at_cursor()?;
            let previous = unsafe {
                SetWindowLongPtrW(root, GWLP_WNDPROC, rotate_wndproc as *const () as isize)
            };
            if previous == 0 {
                eprintln!("photrez: cursor subclass failed to install");
                return None;
            }
            let _ = SUBCLASSED_HWND.set(root);
            Some(unsafe { std::mem::transmute::<isize, WndProc>(previous) })
        })
    }

    /// Drop every custom cursor mode and restore the arrow.
    pub(super) fn reset() {
        let was_custom = MODE.with(|state| {
            let custom = state.get() != Mode::Default;
            state.set(Mode::Default);
            custom
        });
        if was_custom {
            restore_arrow();
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::Cell;

    thread_local! {
        static PHOTREZ_POINTER: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn set_rotate(_active: bool, _direction: u8) {}

    pub(super) fn set_brush_hidden(_active: bool) {}

    pub(super) fn set_tool_cursor(_index: Option<u8>) {}

    pub(super) fn reapply_active() {}

    pub(super) fn set_canvas_rect(
        _bounds: Option<(f32, f32, f32, f32)>,
        _capture_active: bool,
        _scale: f32,
    ) {
    }

    pub(super) fn available() -> bool {
        false
    }

    pub(super) fn set_photrez_pointer_active(active: bool) {
        let was = PHOTREZ_POINTER.with(|state| state.replace(active));
        if active != was {
            #[cfg(not(test))]
            {
                use objc2_app_kit::NSCursor;
                if active {
                    NSCursor::hide();
                } else {
                    NSCursor::unhide();
                }
            }
        }
    }

    pub(super) fn reset() {
        set_photrez_pointer_active(false);
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub(super) fn set_rotate(_active: bool, _direction: u8) {}

    pub(super) fn set_brush_hidden(_active: bool) {}

    pub(super) fn set_tool_cursor(_index: Option<u8>) {}

    pub(super) fn reapply_active() {}

    pub(super) fn set_canvas_rect(
        _bounds: Option<(f32, f32, f32, f32)>,
        _capture_active: bool,
        _scale: f32,
    ) {
    }

    pub(super) fn available() -> bool {
        false
    }

    pub(super) fn set_photrez_pointer_active(_active: bool) {}

    pub(super) fn reset() {
        set_photrez_pointer_active(false);
    }
}

/// Indices into the tool cursor resource.
pub(crate) const TOOL_EYEDROPPER: u8 = 0;
pub(crate) const TOOL_BUCKET: u8 = 1;
pub(crate) const TOOL_MOVE: u8 = 2;
pub(crate) const TOOL_CLONE: u8 = 3;
pub(crate) const TOOL_GRADIENT: u8 = 4;
#[cfg(windows)]
pub(crate) const TOOL_OPEN_HAND: u8 = 5;
#[cfg(windows)]
pub(crate) const TOOL_GRABBING: u8 = 6;
pub(crate) const BITMAP_TOOL_COUNT: usize = 7;
/// System cursors served through the same SetCursor path.
pub(crate) const CURSOR_CROSSHAIR: u8 = 7;
pub(crate) const CURSOR_IBEAM: u8 = 8;
#[cfg(windows)]
pub(crate) const CURSOR_NOT_ALLOWED: u8 = 9;
#[cfg(windows)]
pub(crate) const CURSOR_RESIZE_NS: u8 = 10;
#[cfg(windows)]
pub(crate) const CURSOR_RESIZE_EW: u8 = 11;
#[cfg(windows)]
pub(crate) const CURSOR_RESIZE_NWSE: u8 = 12;
#[cfg(windows)]
pub(crate) const CURSOR_RESIZE_NESW: u8 = 13;
#[cfg(windows)]
pub(crate) const CURSOR_COUNT: usize = 14;

pub(crate) fn is_bitmap_tool_cursor(index: u8) -> bool {
    usize::from(index) < BITMAP_TOOL_COUNT
}

/// Whether the painted bitmap sprite must stand in for this tool cursor.
pub(crate) fn needs_painted_bitmap_cursor(index: Option<u8>) -> bool {
    !native_tool_cursor_available() && index.is_some_and(is_bitmap_tool_cursor)
}
#[cfg(test)]
thread_local! {
    static LAST_REQUEST: Cell<Option<(bool, u8)>> = const { Cell::new(None) };
    static BRUSH_HIDDEN_REQUEST: Cell<Option<bool>> = const { Cell::new(None) };
    static BRUSH_HIDDEN_CALLS: Cell<u32> = const { Cell::new(0) };
    static TOOL_REQUEST: Cell<Option<Option<u8>>> = const { Cell::new(None) };
}

/// Ask the platform for the rotate cursor at `direction` (0..15, 22.5-degree
/// steps), or let the policy cursor return. The request is recorded for the
/// mounted tests even where no native cursor exists.
pub(crate) fn set_rotate(active: bool, direction: u8) {
    let direction = direction % 16;
    #[cfg(test)]
    LAST_REQUEST.with(|cell| cell.set(Some((active, direction))));
    imp::set_rotate(active, direction);
}

/// Hide the system pointer while the painted brush ring is visible. The
/// painted ring is the only pointer for these tools, so the OS arrow must not
/// sit on top of it.
pub(crate) fn set_brush_hidden(active: bool) {
    #[cfg(test)]
    {
        BRUSH_HIDDEN_REQUEST.with(|cell| cell.set(Some(active)));
        BRUSH_HIDDEN_CALLS.with(|cell| cell.set(cell.get() + 1));
    }
    imp::set_brush_hidden(active);
}

/// Show a tool icon cursor, or return to the policy cursor.
pub(crate) fn set_tool_cursor(index: Option<u8>) {
    #[cfg(test)]
    TOOL_REQUEST.with(|cell| cell.set(Some(index)));
    imp::set_tool_cursor(index);
}

/// Drop a stale custom cursor after the window loses activation.
pub(crate) fn reset() {
    imp::reset();
}

/// Re-assert the active custom cursor over the canvas after a repaint.
pub(crate) fn reapply_active() {
    imp::reapply_active();
}

/// Whether this build can replace the painted sprite with an OS-drawn cursor.
pub(crate) fn native_rotate_available() -> bool {
    imp::available()
}

/// Whether this build installs OS-drawn tool icon cursors over the canvas.
pub(crate) fn native_tool_cursor_available() -> bool {
    cfg!(windows)
}

/// Painted cursor box in logical px: matches the 24px native cursor elsewhere, honor XCURSOR_SIZE on Linux/FreeBSD.
const DEFAULT_PAINTED_CURSOR_PX: f32 = 24.0;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
const MIN_PAINTED_CURSOR_PX: f32 = 8.0;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
const MAX_PAINTED_CURSOR_PX: f32 = 512.0;

pub(crate) fn painted_cursor_size() -> f32 {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use std::sync::OnceLock;
        static XCURSOR_SIZE: OnceLock<f32> = OnceLock::new();
        *XCURSOR_SIZE.get_or_init(|| {
            parse_painted_cursor_size(std::env::var("XCURSOR_SIZE").ok().as_deref())
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        DEFAULT_PAINTED_CURSOR_PX
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn parse_painted_cursor_size(preference: Option<&str>) -> f32 {
    preference
        .and_then(|raw| raw.trim().parse::<f32>().ok())
        .filter(|px| (MIN_PAINTED_CURSOR_PX..=MAX_PAINTED_CURSOR_PX).contains(px))
        .unwrap_or(DEFAULT_PAINTED_CURSOR_PX)
}
/// The tool cursor resource index for this tool and policy, if any.
pub(crate) fn tool_cursor_index(
    tool: crate::state::ToolId,
    policy: crate::input_policy::CursorPolicy,
) -> Option<u8> {
    use crate::input_policy::CursorPolicy;
    // Non-Windows bitmap fallback has no records for these: Windows-only.
    #[cfg(windows)]
    {
        match policy {
            CursorPolicy::OpenHand => return Some(TOOL_OPEN_HAND),
            CursorPolicy::Grabbing => return Some(TOOL_GRABBING),
            CursorPolicy::NotAllowed => return Some(CURSOR_NOT_ALLOWED),
            CursorPolicy::ResizeNs => return Some(CURSOR_RESIZE_NS),
            CursorPolicy::ResizeEw => return Some(CURSOR_RESIZE_EW),
            CursorPolicy::ResizeNwse => return Some(CURSOR_RESIZE_NWSE),
            CursorPolicy::ResizeNesw => return Some(CURSOR_RESIZE_NESW),
            _ => {}
        }
    }
    match (tool, policy) {
        (crate::state::ToolId::Eyedropper, CursorPolicy::Crosshair) => Some(TOOL_EYEDROPPER),
        (crate::state::ToolId::PaintBucket, CursorPolicy::Crosshair) => Some(TOOL_BUCKET),
        (crate::state::ToolId::Move, CursorPolicy::SystemDefault) => Some(TOOL_MOVE),
        (_, CursorPolicy::Cloning) => Some(TOOL_CLONE),
        (crate::state::ToolId::Gradient, CursorPolicy::Crosshair) => Some(TOOL_GRADIENT),
        // Crop keeps the OS arrow inside the frame; only Crosshair aims it.
        (crate::state::ToolId::Crop, CursorPolicy::Crosshair) => Some(CURSOR_CROSSHAIR),
        // Serve crosshair/I-beam through the same SetCursor path as tool icons.
        (
            crate::state::ToolId::Selection | crate::state::ToolId::Shape,
            CursorPolicy::Crosshair,
        ) => Some(CURSOR_CROSSHAIR),
        (crate::state::ToolId::Text, CursorPolicy::Text) => Some(CURSOR_IBEAM),
        _ => None,
    }
}

/// Hide or show the platform pointer while Photrez paints the only cursor.
pub(crate) fn set_photrez_pointer_active(active: bool) {
    imp::set_photrez_pointer_active(active);
}

/// Publish the canvas client rect and whether a canvas drag owns the pointer.
pub(crate) fn set_canvas_rect(
    bounds: Option<(f32, f32, f32, f32)>,
    capture_active: bool,
    scale: f32,
) {
    imp::set_canvas_rect(bounds, capture_active, scale);
}

/// Whether a client-area point lies inside the canvas rect.
#[cfg_attr(not(windows), allow(dead_code))] // Only the Win32 cursor subclass consumes it.
fn canvas_rect_contains(rect: (f32, f32, f32, f32), point: (f32, f32)) -> bool {
    point.0 >= rect.0
        && point.1 >= rect.1
        && point.0 <= rect.0 + rect.2
        && point.1 <= rect.1 + rect.3
}

/// The top-level window under the pointer, for the ring overlay's owner.
#[cfg(all(windows, not(test)))]
pub(crate) fn root_window_at_cursor() -> Option<isize> {
    imp::root_window_at_cursor()
}

/// The 22.5-degree bucket of `point` about `center`, with 0 at the right and
/// increasing clockwise. The rotate cursor uses it to face the hovered side
/// or corner.
pub(crate) fn direction_bucket(center: (f64, f64), point: (f64, f64)) -> u8 {
    let angle = (point.1 - center.1).atan2(point.0 - center.0);
    let bucket = (angle / (std::f64::consts::PI / 8.0)).round();
    bucket.rem_euclid(16.0) as u8
}

#[cfg(test)]
pub(crate) fn take_last_request_for_test() -> Option<(bool, u8)> {
    LAST_REQUEST.with(|cell| cell.take())
}

#[cfg(test)]
pub(crate) fn take_brush_hidden_request_for_test() -> Option<bool> {
    BRUSH_HIDDEN_REQUEST.with(|cell| cell.take())
}

#[cfg(test)]
pub(crate) fn take_brush_hidden_calls_for_test() -> u32 {
    BRUSH_HIDDEN_CALLS.with(|cell| cell.replace(0))
}

#[cfg(test)]
pub(crate) fn take_tool_cursor_request_for_test() -> Option<Option<u8>> {
    TOOL_REQUEST.with(|cell| cell.take())
}

#[cfg(test)]
mod painted_size_tests {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn painted_cursor_size_follows_xcursor_size_within_sane_bounds() {
        assert_eq!(super::parse_painted_cursor_size(Some("32")), 32.0);
        assert_eq!(super::parse_painted_cursor_size(Some(" 48 ")), 48.0);
        assert_eq!(
            super::parse_painted_cursor_size(None),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::parse_painted_cursor_size(Some("junk")),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::parse_painted_cursor_size(Some("4")),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::parse_painted_cursor_size(Some("600")),
            super::DEFAULT_PAINTED_CURSOR_PX
        );
        assert_eq!(
            super::painted_cursor_size(),
            super::parse_painted_cursor_size(std::env::var("XCURSOR_SIZE").ok().as_deref())
        );
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    #[test]
    fn painted_cursor_size_matches_the_native_cursor_box() {
        assert_eq!(super::painted_cursor_size(), 24.0);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyCursor, HCURSOR};

    const RESOURCE: &[u8] = include_bytes!("../../assets/cursors/rotate_directions.curres");

    /// The embedded resources start with the cursor hotspot and a 64x64,
    /// 32bpp DIB whose height covers the XOR and AND masks.
    #[test]
    fn cursor_resources_are_sixteen_64px_alpha_bitmaps() {
        assert_eq!(RESOURCE.len(), 271_040);
        for record in RESOURCE.as_chunks::<16_940>().0.iter() {
            assert_eq!(u16::from_le_bytes([record[0], record[1]]), 32);
            assert_eq!(u16::from_le_bytes([record[2], record[3]]), 32);
            let dib = &record[4..];
            assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
            assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 64);
            assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 128);
            assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
            let xor = &dib[40..40 + 16_384];
            let and_mask = &dib[40 + 16_384..];
            assert!(and_mask.iter().all(|&b| b == 0), "AND mask must be zero");
            assert!(
                xor.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| (1..255).contains(&px[3])),
                "rotate cursor must carry anti-aliased partial alpha"
            );
        }
    }

    const TOOL_RESOURCE: &[u8] = include_bytes!("../../assets/cursors/tool_cursors.curres");

    #[test]
    fn tool_cursor_resources_are_seven_64px_icons() {
        assert_eq!(TOOL_RESOURCE.len(), 118_580);
        let hotspots = [
            (6, 58),
            (5, 3),
            (5, 3),
            (5, 3),
            (22, 22),
            (32, 32),
            (32, 32),
        ];
        for (record, (hotspot_x, hotspot_y)) in
            TOOL_RESOURCE.as_chunks::<16_940>().0.iter().zip(hotspots)
        {
            assert_eq!(u16::from_le_bytes([record[0], record[1]]), hotspot_x);
            assert_eq!(u16::from_le_bytes([record[2], record[3]]), hotspot_y);
            let dib = &record[4..];
            assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
            assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 64);
            assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 128);
            assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
            let xor = &dib[40..40 + 16_384];
            let and_mask = &dib[40 + 16_384..];
            assert!(and_mask.iter().all(|&b| b == 0), "AND mask must be zero");
            assert!(
                xor.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| (1..255).contains(&px[3])),
                "tool cursor must carry anti-aliased partial alpha"
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn bitmap_tool_cursors_need_painting_without_the_native_path() {
        assert!(super::needs_painted_bitmap_cursor(Some(
            super::TOOL_EYEDROPPER
        )));
        assert!(super::needs_painted_bitmap_cursor(Some(super::TOOL_CLONE)));
        assert!(!super::needs_painted_bitmap_cursor(Some(
            super::CURSOR_CROSSHAIR
        )));
        assert!(!super::needs_painted_bitmap_cursor(None));
    }

    #[cfg(windows)]
    #[test]
    fn target_cursor_size_scales_base_size_with_dpi_and_clamps() {
        assert_eq!(super::imp::target_cursor_size(32, 1.0), 32);
        assert_eq!(super::imp::target_cursor_size(32, 1.25), 40);
        assert_eq!(super::imp::target_cursor_size(32, 1.5), 48);
        assert_eq!(super::imp::target_cursor_size(48, 1.25), 60);
        assert_eq!(super::imp::target_cursor_size(48, 2.0), 96);
        assert_eq!(super::imp::target_cursor_size(64, 1.25), 80);
        assert_eq!(super::imp::target_cursor_size(16, 1.0), 32);
        assert_eq!(super::imp::target_cursor_size(160, 1.0), 128);
        assert_eq!(super::imp::target_cursor_size(48, f32::NAN), 48);
    }

    #[cfg(windows)]
    #[test]
    fn every_tool_cursor_resource_creates_a_cursor_handle() {
        for target_size in [32, 40, 48, 60] {
            let cursors = super::imp::build_tools_for_test(target_size);
            for cursor in cursors.into_iter() {
                let cursor = cursor.expect("the tool cursor resource builds");
                unsafe {
                    DestroyCursor(cursor);
                }
            }
        }
    }

    #[test]
    fn tool_cursor_requests_are_recorded() {
        let _ = super::take_tool_cursor_request_for_test();
        super::set_tool_cursor(Some(super::TOOL_BUCKET));
        assert_eq!(
            super::take_tool_cursor_request_for_test(),
            Some(Some(super::TOOL_BUCKET))
        );
        super::set_tool_cursor(None);
        assert_eq!(super::take_tool_cursor_request_for_test(), Some(None));
    }

    /// Crosshair-policy tools and Text must request a system cursor through
    /// the same SetCursor path as the custom tool glyphs; the canvas pointer
    /// surface covers the div that would otherwise carry the GPUI cursor
    /// style, so without this the OS pointer stays an arrow.
    #[test]
    fn crosshair_and_text_tools_request_system_cursors() {
        use crate::input_policy::CursorPolicy;
        use crate::state::ToolId;
        assert_eq!(
            super::tool_cursor_index(ToolId::Selection, CursorPolicy::Crosshair),
            Some(super::CURSOR_CROSSHAIR)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Gradient, CursorPolicy::Crosshair),
            Some(super::TOOL_GRADIENT)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Shape, CursorPolicy::Crosshair),
            Some(super::CURSOR_CROSSHAIR)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Text, CursorPolicy::Text),
            Some(super::CURSOR_IBEAM)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Move, CursorPolicy::SystemDefault),
            Some(super::TOOL_MOVE)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Move, CursorPolicy::Cloning),
            Some(super::TOOL_CLONE)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Move, CursorPolicy::Rotate),
            None
        );
    }

    /// Pan, refusal and resize take a system cursor over any tool glyph.
    #[cfg(windows)]
    #[test]
    fn pointer_affordances_request_their_system_cursors() {
        use crate::input_policy::CursorPolicy;
        use crate::state::ToolId;
        for (policy, expected) in [
            (CursorPolicy::NotAllowed, super::CURSOR_NOT_ALLOWED),
            (CursorPolicy::ResizeNs, super::CURSOR_RESIZE_NS),
            (CursorPolicy::ResizeEw, super::CURSOR_RESIZE_EW),
            (CursorPolicy::ResizeNwse, super::CURSOR_RESIZE_NWSE),
            (CursorPolicy::ResizeNesw, super::CURSOR_RESIZE_NESW),
        ] {
            assert_eq!(
                super::tool_cursor_index(ToolId::Crop, policy),
                Some(expected),
                "{policy:?} wins over the Crop tool"
            );
            assert_eq!(
                super::tool_cursor_index(ToolId::Brush, policy),
                Some(expected),
                "{policy:?} wins over the Brush tool"
            );
        }
        assert_eq!(
            super::tool_cursor_index(ToolId::Move, CursorPolicy::OpenHand),
            Some(super::TOOL_OPEN_HAND)
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Move, CursorPolicy::Grabbing),
            Some(super::TOOL_GRABBING)
        );
    }

    /// Crop keeps the OS arrow inside the frame; only Crosshair aims it.
    #[test]
    fn crop_keeps_the_arrow_inside_the_frame() {
        use crate::input_policy::CursorPolicy;
        use crate::state::ToolId;
        assert_eq!(
            super::tool_cursor_index(ToolId::Crop, CursorPolicy::SystemDefault),
            None
        );
        assert_eq!(
            super::tool_cursor_index(ToolId::Crop, CursorPolicy::Crosshair),
            Some(super::CURSOR_CROSSHAIR)
        );
    }

    #[cfg(windows)]
    #[test]
    fn every_direction_resource_creates_a_cursor_handle() {
        let cursors: [Option<HCURSOR>; 16] = super::imp::build_for_test(48);
        for cursor in cursors.into_iter() {
            let cursor = cursor.expect("the cursor resource builds");
            unsafe {
                DestroyCursor(cursor);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_subclass_claims_only_an_active_client_setcursor() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HTCLIENT, HTNOWHERE, WM_MOUSEMOVE, WM_SETCURSOR,
        };

        assert!(super::imp::wants_custom(WM_SETCURSOR, HTCLIENT, true));
        assert!(!super::imp::wants_custom(WM_SETCURSOR, HTCLIENT, false));
        assert!(!super::imp::wants_custom(WM_MOUSEMOVE, HTCLIENT, true));
        assert!(!super::imp::wants_custom(WM_SETCURSOR, HTNOWHERE, true));
    }

    #[cfg(windows)]
    #[test]
    fn failed_subclass_install_is_retried() {
        use std::{
            cell::Cell,
            sync::{Mutex, OnceLock},
        };

        let installed = OnceLock::new();
        let install_lock = Mutex::new(());
        let attempts = Cell::new(0);

        assert!(!super::imp::install_once(&installed, &install_lock, || {
            attempts.set(attempts.get() + 1);
            None::<()>
        }));
        assert!(super::imp::install_once(&installed, &install_lock, || {
            attempts.set(attempts.get() + 1);
            Some(())
        }));
        assert!(super::imp::install_once(&installed, &install_lock, || {
            panic!("an installed subclass must not install twice")
        }));
        assert_eq!(attempts.get(), 2);
    }

    #[test]
    fn direction_buckets_follow_the_hovered_side() {
        let center = (100.0, 75.0);
        assert_eq!(super::direction_bucket(center, (110.0, 75.0)), 0, "right");
        assert_eq!(
            super::direction_bucket(center, (110.0, 65.0)),
            14,
            "top-right"
        );
        assert_eq!(super::direction_bucket(center, (100.0, 65.0)), 12, "top");
        assert_eq!(super::direction_bucket(center, (90.0, 75.0)), 8, "left");
        assert_eq!(super::direction_bucket(center, (100.0, 85.0)), 4, "bottom");
    }

    #[test]
    fn the_canvas_rect_guard_rejects_points_outside() {
        let rect = (10.0, 20.0, 100.0, 50.0);
        assert!(super::canvas_rect_contains(rect, (10.0, 20.0)));
        assert!(super::canvas_rect_contains(rect, (110.0, 70.0)));
        assert!(super::canvas_rect_contains(rect, (60.0, 45.0)));
        assert!(!super::canvas_rect_contains(rect, (9.9, 45.0)));
        assert!(!super::canvas_rect_contains(rect, (60.0, 70.1)));
    }
}
