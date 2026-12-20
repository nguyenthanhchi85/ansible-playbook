//! `powermenu_hook.dll`: global window hook loaded into every GUI process of the
//! same bitness. It adds PowerMenu's items to the system menu when it opens and
//! carries out the commands inside the owning process.
//!
//! Panics must never escape into a foreign process, so every entry point runs
//! under `catch_unwind` and keeps going on error.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use pm_common::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, TRUE, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass, SetPriorityClass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static HOOK_CWP: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
static HOOK_MSG: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
static TRAY_MSG: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------------------
// Exports (cdecl, so names are undecorated on x86 too)
// ---------------------------------------------------------------------------

/// Install the global hooks. Returns 1 on success.
#[no_mangle]
pub extern "C" fn pm_install() -> i32 {
    unsafe {
        if !HOOK_CWP.load(Ordering::SeqCst).is_null() {
            return 1;
        }
        let mut hmod = null_mut();
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            pm_install as *const () as *const u16,
            &mut hmod,
        ) == 0
        {
            return 0;
        }
        let cwp = SetWindowsHookExW(WH_CALLWNDPROC, Some(cwp_proc), hmod, 0);
        let msg = SetWindowsHookExW(WH_GETMESSAGE, Some(getmsg_proc), hmod, 0);
        if cwp.is_null() || msg.is_null() {
            if !cwp.is_null() {
                UnhookWindowsHookEx(cwp);
            }
            if !msg.is_null() {
                UnhookWindowsHookEx(msg);
            }
            return 0;
        }
        HOOK_CWP.store(cwp, Ordering::SeqCst);
        HOOK_MSG.store(msg, Ordering::SeqCst);
        1
    }
}

/// Remove the global hooks.
#[no_mangle]
pub extern "C" fn pm_uninstall() {
    unsafe {
        let cwp = HOOK_CWP.swap(null_mut(), Ordering::SeqCst);
        let msg = HOOK_MSG.swap(null_mut(), Ordering::SeqCst);
        if !cwp.is_null() {
            UnhookWindowsHookEx(cwp);
        }
        if !msg.is_null() {
            UnhookWindowsHookEx(msg);
        }
    }
}

// ---------------------------------------------------------------------------
// Hook procedures
// ---------------------------------------------------------------------------

unsafe extern "system" fn cwp_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam != 0 {
        let _ = catch_unwind(|| on_sent_message(&*(lparam as *const CWPSTRUCT)));
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn getmsg_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam == PM_REMOVE as usize && lparam != 0 {
        let msg = &mut *(lparam as *mut MSG);
        if msg.message == WM_SYSCOMMAND {
            let handled =
                catch_unwind(AssertUnwindSafe(|| handle_command(msg.hwnd, msg.wParam))).unwrap_or(false);
            if handled {
                // The application never sees our command.
                msg.message = WM_NULL;
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

unsafe fn on_sent_message(cwp: &CWPSTRUCT) {
    match cwp.message {
        WM_INITMENUPOPUP => {
            let is_system_menu = (cwp.lParam as u32 >> 16) & 0xFFFF != 0;
            let hmenu = cwp.wParam as HMENU;
            // Only the system menu itself (it has Close), not its submenus.
            if is_system_menu && GetMenuState(hmenu, SC_CLOSE, MF_BYCOMMAND) != u32::MAX {
                refresh_menu(cwp.hwnd, hmenu);
            }
        }
        WM_SYSCOMMAND => {
            // Sent (not posted) commands; DefWindowProc ignores unknown ids.
            handle_command(cwp.hwnd, cwp.wParam);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Menu
// ---------------------------------------------------------------------------

unsafe fn insert(
    menu: HMENU,
    text: Option<&str>,
    id: u32,
    checked: bool,
    radio: bool,
    submenu: HMENU,
    data: usize,
) {
    let mut wtext = text.map(wide).unwrap_or_default();
    let mut mii: MENUITEMINFOW = std::mem::zeroed();
    mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
    mii.fMask = MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_DATA;
    mii.wID = id;
    mii.dwItemData = data;
    if text.is_some() {
        mii.fMask |= MIIM_STRING;
        mii.dwTypeData = wtext.as_mut_ptr();
        mii.fType = if radio { MFT_RADIOCHECK } else { MFT_STRING };
    } else {
        mii.fType = MFT_SEPARATOR;
    }
    mii.fState = if checked { MFS_CHECKED } else { MFS_UNCHECKED };
    if !submenu.is_null() {
        mii.fMask |= MIIM_SUBMENU;
        mii.hSubMenu = submenu;
    }
    let pos = GetMenuItemCount(menu).max(0) as u32;
    InsertMenuItemW(menu, pos, TRUE, &mii);
}

/// Rebuild our part of the system menu with the current state of the window.
unsafe fn refresh_menu(hwnd: HWND, hmenu: HMENU) {
    remove_items(hmenu);
    let flags = read_flags();
    if flags == 0 {
        return;
    }
    let root = root_of(hwnd);
    insert(hmenu, None, 0, false, false, null_mut(), ITEM_MAGIC);

    if flags & EXT_PRIORITY != 0 {
        let sub = CreatePopupMenu();
        let current = GetPriorityClass(GetCurrentProcess());
        for (i, (class, name)) in PRIORITIES.iter().enumerate() {
            let id = ID_PRIORITY_BASE + i as u32 * ID_STEP;
            insert(sub, Some(name), id, *class == current, true, null_mut(), 0);
        }
        insert(hmenu, Some(labels::PRIORITY), ID_POPUP_PRIORITY, false, false, sub, ITEM_MAGIC);
    }

    if flags & EXT_TRANSPARENCY != 0 {
        let sub = CreatePopupMenu();
        let current = ((get_transparency(root) as u32 + 5) / 10 * 10).min(90) as u8;
        for (i, level) in TRANSPARENCY_LEVELS.iter().enumerate() {
            let id = ID_TRANS_BASE + i as u32 * ID_STEP;
            let text = if *level == 0 { labels::OPAQUE.to_string() } else { format!("&{level}%") };
            insert(sub, Some(&text), id, *level == current, true, null_mut(), 0);
        }
        insert(hmenu, Some(labels::TRANSPARENCY), ID_POPUP_TRANS, false, false, sub, ITEM_MAGIC);
    }

    if flags & EXT_ALWAYS_ON_TOP != 0 {
        insert(hmenu, Some(labels::ALWAYS_ON_TOP), ID_TOPMOST, is_topmost(root), false, null_mut(), ITEM_MAGIC);
    }

    if flags & EXT_MINIMIZE_TO_TRAY != 0 {
        insert(hmenu, Some(labels::MINIMIZE_TO_TRAY), ID_TRAY, false, false, null_mut(), ITEM_MAGIC);
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

unsafe fn root_of(hwnd: HWND) -> HWND {
    let root = GetAncestor(hwnd, GA_ROOT);
    if root.is_null() {
        hwnd
    } else {
        root
    }
}

fn index_in(id: u32, base: u32, count: usize) -> Option<usize> {
    if id >= base && id < base + count as u32 * ID_STEP {
        Some(((id - base) / ID_STEP) as usize)
    } else {
        None
    }
}

/// Carry out one of our system commands. Returns false for anything else.
unsafe fn handle_command(hwnd: HWND, wparam: WPARAM) -> bool {
    let id = (wparam as u32) & 0xFFF0;
    let root = root_of(hwnd);

    if let Some(i) = index_in(id, ID_PRIORITY_BASE, PRIORITIES.len()) {
        // The hook runs inside the window's process.
        SetPriorityClass(GetCurrentProcess(), PRIORITIES[i].0);
        return true;
    }
    if let Some(i) = index_in(id, ID_TRANS_BASE, TRANSPARENCY_LEVELS.len()) {
        set_transparency(root, TRANSPARENCY_LEVELS[i]);
        return true;
    }
    match id {
        ID_TOPMOST => {
            set_topmost(root, !is_topmost(root));
            true
        }
        ID_TRAY => {
            let class = wide(MAIN_CLASS);
            let main = FindWindowW(class.as_ptr(), std::ptr::null());
            if !main.is_null() {
                PostMessageW(main, tray_msg(), root as usize, 0);
            }
            true
        }
        _ => false,
    }
}

fn tray_msg() -> u32 {
    let m = TRAY_MSG.load(Ordering::Relaxed);
    if m != 0 {
        return m;
    }
    let name = wide(TRAY_MSG_NAME);
    let m = unsafe { RegisterWindowMessageW(name.as_ptr()) };
    TRAY_MSG.store(m, Ordering::Relaxed);
    m
}
