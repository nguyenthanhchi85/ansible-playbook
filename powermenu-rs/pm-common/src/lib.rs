//! Code shared by `powermenu.exe` and `powermenu_hook.dll`: names, command ids,
//! the shared configuration block and window helpers.
#![allow(clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    CloseHandle, BOOL, COLORREF, FALSE, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, TRUE,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows_sys::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
    IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// Window class of the hidden main window of `powermenu.exe`.
pub const MAIN_CLASS: &str = "PowerMenuRs.Main";
/// Window class of the message-only window of the 32-bit helper.
pub const HELPER_CLASS: &str = "PowerMenuRs.Helper32";
/// Named shared memory holding the enabled extensions.
pub const CONFIG_MAPPING: &str = "Local\\PowerMenuRs.Config";
/// Registered message posted by the hook to the main window: wParam = HWND to tray.
pub const TRAY_MSG_NAME: &str = "PowerMenuRs.MinimizeToTray";
/// Window property set when PowerMenu itself added WS_EX_LAYERED to a window.
pub const LAYERED_PROP: &str = "PowerMenuRs.AddedLayered";
/// `dwItemData` of every item PowerMenu puts directly into a system menu.
pub const ITEM_MAGIC: usize = 0x504D_5253; // "PMRS"
/// `COPYDATASTRUCT::dwData` for command lines forwarded to a running instance.
pub const COPYDATA_ARGS: usize = 0x504D_4152;

pub const HOOK_DLL: &str = if cfg!(target_pointer_width = "32") {
    "powermenu_hook32.dll"
} else {
    "powermenu_hook.dll"
};
pub const HELPER32_EXE: &str = "powermenu32.exe";

// ---------------------------------------------------------------------------
// Extensions (bit flags)
// ---------------------------------------------------------------------------

pub const EXT_PRIORITY: u32 = 1;
pub const EXT_TRANSPARENCY: u32 = 2;
pub const EXT_ALWAYS_ON_TOP: u32 = 4;
pub const EXT_MINIMIZE_TO_TRAY: u32 = 8;
pub const EXT_ALL: u32 = 15;

// ---------------------------------------------------------------------------
// System menu command ids. WM_SYSCOMMAND uses the low 4 bits internally, so all
// ids are multiples of 16 and below 0xF000 (SC_SIZE).
// ---------------------------------------------------------------------------

pub const ID_PRIORITY_BASE: u32 = 0x7100;
pub const ID_TRANS_BASE: u32 = 0x7200;
pub const ID_TOPMOST: u32 = 0x7300;
pub const ID_TRAY: u32 = 0x7310;
pub const ID_POPUP_PRIORITY: u32 = 0x7400;
pub const ID_POPUP_TRANS: u32 = 0x7410;
pub const ID_STEP: u32 = 0x10;

pub const PRIORITIES: [(u32, &str); 6] = [
    (REALTIME_PRIORITY_CLASS, "&Realtime"),
    (HIGH_PRIORITY_CLASS, "&High"),
    (ABOVE_NORMAL_PRIORITY_CLASS, "&Above Normal"),
    (NORMAL_PRIORITY_CLASS, "&Normal"),
    (BELOW_NORMAL_PRIORITY_CLASS, "&Below Normal"),
    (IDLE_PRIORITY_CLASS, "&Idle"),
];

/// Transparency levels in percent shown in the menu (0 = opaque).
pub const TRANSPARENCY_LEVELS: [u8; 10] = [0, 10, 20, 30, 40, 50, 60, 70, 80, 90];

pub mod labels {
    pub const PRIORITY: &str = "&Priority";
    pub const TRANSPARENCY: &str = "&Transparency";
    pub const OPAQUE: &str = "&Opaque";
    pub const ALWAYS_ON_TOP: &str = "Always On &Top";
    pub const MINIMIZE_TO_TRAY: &str = "Minimize To Tra&y";
}

// ---------------------------------------------------------------------------
// Strings
// ---------------------------------------------------------------------------

/// UTF-16, NUL-terminated.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub unsafe fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

// ---------------------------------------------------------------------------
// Shared configuration
// ---------------------------------------------------------------------------

#[repr(C)]
struct SharedConfig {
    magic: u32,
    flags: AtomicU32,
}

const CONFIG_MAGIC: u32 = 0x504D_4346;

/// Owner side of the configuration block (lives in powermenu.exe).
pub struct ConfigMapping {
    handle: HANDLE,
    view: *mut SharedConfig,
}

impl ConfigMapping {
    pub fn create(flags: u32) -> Option<Self> {
        unsafe {
            let name = wide(CONFIG_MAPPING);
            let size = std::mem::size_of::<SharedConfig>() as u32;
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                null(),
                PAGE_READWRITE,
                0,
                size,
                name.as_ptr(),
            );
            if handle.is_null() {
                return None;
            }
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size as usize).Value
                as *mut SharedConfig;
            if view.is_null() {
                CloseHandle(handle);
                return None;
            }
            (*view).flags.store(flags, Ordering::SeqCst);
            (*view).magic = CONFIG_MAGIC;
            Some(Self { handle, view })
        }
    }

    pub fn set_flags(&self, flags: u32) {
        unsafe { (*self.view).flags.store(flags, Ordering::SeqCst) }
    }
}

impl Drop for ConfigMapping {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as *mut c_void });
            CloseHandle(self.handle);
        }
    }
}

static CONFIG_VIEW: AtomicPtr<SharedConfig> = AtomicPtr::new(null_mut());

/// Reader side (inside hooked processes). Falls back to "all enabled" when the
/// block cannot be opened (e.g. a low-integrity process).
pub fn read_flags() -> u32 {
    unsafe {
        let mut view = CONFIG_VIEW.load(Ordering::Acquire);
        if view.is_null() {
            let name = wide(CONFIG_MAPPING);
            let h = OpenFileMappingW(FILE_MAP_READ, FALSE, name.as_ptr());
            if h.is_null() {
                return EXT_ALL;
            }
            let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0).Value as *mut SharedConfig;
            CloseHandle(h); // the view keeps the section alive
            if v.is_null() {
                return EXT_ALL;
            }
            match CONFIG_VIEW.compare_exchange(null_mut(), v, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => view = v,
                Err(existing) => {
                    UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: v as *mut c_void });
                    view = existing;
                }
            }
        }
        if (*view).magic != CONFIG_MAGIC {
            return EXT_ALL;
        }
        (*view).flags.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------
// Window operations (work in-process and cross-process)
// ---------------------------------------------------------------------------

unsafe fn ex_style(hwnd: HWND) -> u32 {
    GetWindowLongW(hwnd, GWL_EXSTYLE) as u32
}

pub unsafe fn is_topmost(hwnd: HWND) -> bool {
    ex_style(hwnd) & WS_EX_TOPMOST != 0
}

pub unsafe fn set_topmost(hwnd: HWND, on: bool) {
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    SetWindowPos(
        hwnd,
        after,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
    );
}

/// Current transparency in percent (0 = opaque).
pub unsafe fn get_transparency(hwnd: HWND) -> u8 {
    if ex_style(hwnd) & WS_EX_LAYERED == 0 {
        return 0;
    }
    let mut key: COLORREF = 0;
    let mut alpha: u8 = 255;
    let mut flags = 0;
    if GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) == 0
        || flags & LWA_ALPHA == 0
    {
        return 0;
    }
    (((255 - alpha as u32) * 100 + 127) / 255) as u8
}

/// Set transparency in percent (0 = opaque, max 95 so the window never vanishes).
pub unsafe fn set_transparency(hwnd: HWND, percent: u8) {
    let percent = percent.min(95) as u32;
    let style = ex_style(hwnd);
    let layered = style & WS_EX_LAYERED != 0;
    let prop = wide(LAYERED_PROP);

    let mut key: COLORREF = 0;
    let mut alpha: u8 = 255;
    let mut flags = 0;
    if layered {
        GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags);
    }

    if percent == 0 {
        if !layered {
            return;
        }
        if !GetPropW(hwnd, prop.as_ptr()).is_null() {
            // We made it layered: undo completely.
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            SetWindowLongW(hwnd, GWL_EXSTYLE, (style & !WS_EX_LAYERED) as i32);
            RemovePropW(hwnd, prop.as_ptr());
            RedrawWindow(hwnd, null(), null_mut(), RDW_ERASE | RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN);
        } else {
            SetLayeredWindowAttributes(hwnd, key, 255, flags | LWA_ALPHA);
        }
        return;
    }

    if !layered {
        SetPropW(hwnd, prop.as_ptr(), 1 as HANDLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, (style | WS_EX_LAYERED) as i32);
        flags = 0;
    }
    let alpha = (255 - percent * 255 / 100) as u8;
    SetLayeredWindowAttributes(hwnd, key, alpha, flags | LWA_ALPHA);
}

use windows_sys::Win32::Graphics::Gdi::{
    RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE,
};

// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

/// Remove every item PowerMenu added to a (system) menu.
pub unsafe fn remove_items(hmenu: HMENU) {
    let count = GetMenuItemCount(hmenu);
    for pos in (0..count.max(0)).rev() {
        let mut mii: MENUITEMINFOW = std::mem::zeroed();
        mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
        mii.fMask = MIIM_DATA;
        if GetMenuItemInfoW(hmenu, pos as u32, TRUE, &mut mii) != 0 && mii.dwItemData == ITEM_MAGIC {
            DeleteMenu(hmenu, pos as u32, MF_BYPOSITION);
        }
    }
}

// ---------------------------------------------------------------------------
// Window enumeration
// ---------------------------------------------------------------------------

/// Top-level windows whose title contains `needle` (case-insensitive).
pub fn find_windows(needle: &str, visible_only: bool) -> Vec<HWND> {
    struct Ctx {
        needle: String,
        visible_only: bool,
        out: Vec<HWND>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, l: LPARAM) -> BOOL {
        let ctx = &mut *(l as *mut Ctx);
        if ctx.visible_only && IsWindowVisible(hwnd) == 0 {
            return TRUE;
        }
        let title = window_title(hwnd);
        if !title.is_empty() && title.to_lowercase().contains(&ctx.needle) {
            ctx.out.push(hwnd);
        }
        TRUE
    }
    let mut ctx = Ctx { needle: needle.to_lowercase(), visible_only, out: Vec::new() };
    unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM) };
    ctx.out
}

/// All top-level windows.
pub fn all_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, l: LPARAM) -> BOOL {
        (*(l as *mut Vec<HWND>)).push(hwnd);
        TRUE
    }
    let mut out: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(cb), &mut out as *mut Vec<HWND> as LPARAM) };
    out
}
