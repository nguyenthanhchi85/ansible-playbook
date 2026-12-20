//! PowerMenu (Rust rewrite).
//!
//! The executable installs the global hook from `powermenu_hook.dll`, which adds
//! Priority / Transparency / Always On Top / Minimize To Tray to the system menu
//! of every window. This process owns the tray icons of windows minimized to the
//! tray, PowerMenu's own tray icon and the command line interface.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod cli;

#[cfg(not(windows))]
fn main() {
    eprintln!("PowerMenu only runs on Windows.");
}

#[cfg(windows)]
fn main() {
    app::main();
}

#[cfg(windows)]
mod app {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use pm_common::*;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use crate::cli::{self, Cmd, Toggle};

    const VERSION: &str = env!("CARGO_PKG_VERSION");
    const WM_TRAY_NOTIFY: u32 = WM_APP + 1;
    const TIMER_PURGE: usize = 1;
    const SELF_ICON_ID: u32 = 0;

    // Tray menu ids
    const CMD_RESTORE_ALL: usize = 2;
    const CMD_HELP: usize = 3;
    const CMD_ABOUT: usize = 4;
    const CMD_EXIT: usize = 5;
    const CMD_EXT_BASE: usize = 10; // + bit index
    const CMD_RESTORE_BASE: usize = 1000; // + entry index
    const CMD_ENTRY_RESTORE: usize = 1;
    const CMD_ENTRY_CLOSE: usize = 2;

    static QUIET: AtomicBool = AtomicBool::new(false);

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    fn message(text: &str, flags: MESSAGEBOX_STYLE) {
        if QUIET.load(Ordering::Relaxed) {
            return;
        }
        let t = wide(text);
        let c = wide("PowerMenu");
        unsafe { MessageBoxW(null_mut(), t.as_ptr(), c.as_ptr(), flags | MB_SETFOREGROUND) };
    }

    fn about_text() -> String {
        format!(
            "PowerMenu {VERSION} (Rust)\n\n\
             Adds Priority, Transparency, Always On Top and Minimize To Tray\n\
             to the system menu of every window.\n\n\
             Re-implementation of the features of PowerMenu 1.51 by Thong Nguyen."
        )
    }

    fn exe_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_default()
    }

    fn register_message(name: &str) -> u32 {
        let w = wide(name);
        unsafe { RegisterWindowMessageW(w.as_ptr()) }
    }

    fn find_main_window() -> HWND {
        let c = wide(MAIN_CLASS);
        unsafe { FindWindowW(c.as_ptr(), null()) }
    }

    /// Tooltip buffer (NOTIFYICONDATAW is packed on x86, so no field references).
    fn tip(text: &str) -> [u16; 128] {
        let mut buf = [0u16; 128];
        for (d, s) in buf.iter_mut().zip(text.encode_utf16().take(127)) {
            *d = s;
        }
        buf
    }

    /// Wake every GUI thread so processes unload the hook DLL promptly.
    fn broadcast_null() {
        unsafe {
            let mut r = 0usize;
            SendMessageTimeoutW(HWND_BROADCAST, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 200, &mut r);
        }
    }

    // -----------------------------------------------------------------------
    // Hook DLL
    // -----------------------------------------------------------------------

    struct HookLib {
        module: HMODULE,
        uninstall: unsafe extern "C" fn(),
    }

    impl HookLib {
        fn load() -> Result<Self, String> {
            let path = exe_dir().join(HOOK_DLL);
            let wpath = wide(&path.to_string_lossy());
            unsafe {
                let module = LoadLibraryW(wpath.as_ptr());
                if module.is_null() {
                    return Err(format!("Cannot load {}", path.display()));
                }
                let install = GetProcAddress(module, c"pm_install".as_ptr() as *const u8);
                let uninstall = GetProcAddress(module, c"pm_uninstall".as_ptr() as *const u8);
                let (Some(install), Some(uninstall)) = (install, uninstall) else {
                    FreeLibrary(module);
                    return Err(format!("{} is not a PowerMenu hook DLL", path.display()));
                };
                let install: unsafe extern "C" fn() -> i32 = std::mem::transmute(install);
                let uninstall: unsafe extern "C" fn() = std::mem::transmute(uninstall);
                if install() == 0 {
                    FreeLibrary(module);
                    return Err("Cannot install the window hook".into());
                }
                Ok(Self { module, uninstall })
            }
        }
    }

    impl Drop for HookLib {
        fn drop(&mut self) {
            unsafe {
                (self.uninstall)();
                FreeLibrary(self.module);
            }
            broadcast_null();
        }
    }

    // -----------------------------------------------------------------------
    // Application state
    // -----------------------------------------------------------------------

    struct Entry {
        hwnd: HWND,
        id: u32,
        hidden_at: Instant,
    }

    struct App {
        hwnd: HWND,
        hide_self: bool,
        flags: u32,
        config: ConfigMapping,
        entries: Vec<Entry>,
        next_id: u32,
        tray_msg: u32,
        taskbar_created: u32,
        hook: Option<HookLib>,
    }

    thread_local! {
        static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    }

    /// Short borrow of the state. Never call anything that runs a modal loop
    /// (menus, message boxes) inside the closure.
    fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
        APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
    }

    impl App {
        fn notify_data(&self, id: u32) -> NOTIFYICONDATAW {
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = id;
            nid
        }

        fn add_self_icon(&self) {
            if self.hide_self {
                return;
            }
            let mut nid = self.notify_data(SELF_ICON_ID);
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY_NOTIFY;
            nid.hIcon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
            nid.szTip = tip("PowerMenu");
            unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        }

        fn remove_icon(&self, id: u32) {
            let nid = self.notify_data(id);
            unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        }

        fn set_hide_self(&mut self, hide: bool) {
            if hide == self.hide_self {
                return;
            }
            self.hide_self = hide;
            if hide {
                self.remove_icon(SELF_ICON_ID);
            } else {
                self.add_self_icon();
            }
        }

        fn set_flags(&mut self, flags: u32) {
            self.flags = flags & EXT_ALL;
            self.config.set_flags(self.flags);
        }

        fn add_window_icon(&self, e: &Entry) {
            let mut nid = self.notify_data(e.id);
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY_NOTIFY;
            nid.hIcon = unsafe { window_icon(e.hwnd) };
            let title = unsafe { window_title(e.hwnd) };
            nid.szTip = tip(if title.is_empty() { "(untitled)" } else { &title });
            unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        }

        fn minimize_to_tray(&mut self, hwnd: HWND) {
            unsafe {
                if hwnd.is_null() || hwnd == self.hwnd || IsWindow(hwnd) == 0 {
                    return;
                }
            }
            if self.entries.iter().any(|e| e.hwnd == hwnd) {
                return;
            }
            self.next_id += 1;
            let e = Entry { hwnd, id: self.next_id, hidden_at: Instant::now() };
            self.add_window_icon(&e);
            unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
            self.entries.push(e);
        }

        fn restore_at(&mut self, index: usize) {
            if index >= self.entries.len() {
                return;
            }
            let e = self.entries.remove(index);
            self.remove_icon(e.id);
            unsafe {
                if IsWindow(e.hwnd) != 0 {
                    ShowWindowAsync(e.hwnd, SW_SHOW);
                    if IsIconic(e.hwnd) != 0 {
                        ShowWindowAsync(e.hwnd, SW_RESTORE);
                    }
                    SetForegroundWindow(e.hwnd);
                }
            }
        }

        fn restore_id(&mut self, id: u32) {
            if let Some(i) = self.entries.iter().position(|e| e.id == id) {
                self.restore_at(i);
            }
        }

        fn restore_all(&mut self) {
            while !self.entries.is_empty() {
                self.restore_at(0);
            }
        }

        /// Drop icons of windows that were closed or shown again by other means.
        fn purge(&mut self) {
            let grace = Duration::from_secs(3);
            let mut i = 0;
            while i < self.entries.len() {
                let e = &self.entries[i];
                let gone = unsafe {
                    IsWindow(e.hwnd) == 0
                        || (e.hidden_at.elapsed() > grace && IsWindowVisible(e.hwnd) != 0)
                };
                if gone {
                    let e = self.entries.remove(i);
                    self.remove_icon(e.id);
                } else {
                    i += 1;
                }
            }
        }

        fn readd_icons(&self) {
            self.add_self_icon();
            for e in &self.entries {
                self.add_window_icon(e);
            }
        }
    }

    unsafe fn window_icon(hwnd: HWND) -> HICON {
        for kind in [ICON_SMALL2, ICON_SMALL, ICON_BIG] {
            let mut r = 0usize;
            SendMessageTimeoutW(hwnd, WM_GETICON, kind as usize, 0, SMTO_ABORTIFHUNG, 200, &mut r);
            if r != 0 {
                return r as HICON;
            }
        }
        #[cfg(target_pointer_width = "64")]
        let (sm, big) = (GetClassLongPtrW(hwnd, GCLP_HICONSM), GetClassLongPtrW(hwnd, GCLP_HICON));
        #[cfg(target_pointer_width = "32")]
        let (sm, big) = (GetClassLongW(hwnd, GCL_HICONSM) as usize, GetClassLongW(hwnd, GCL_HICON) as usize);
        if sm != 0 {
            return sm as HICON;
        }
        if big != 0 {
            return big as HICON;
        }
        LoadIconW(null_mut(), IDI_APPLICATION)
    }

    // -----------------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------------

    fn execute(cmds: Vec<Cmd>) {
        for cmd in cmds {
            match cmd {
                Cmd::Quiet => QUIET.store(true, Ordering::Relaxed),
                Cmd::Helper32 => {}
                Cmd::Close => {
                    if let Some(h) = with_app(|a| a.hwnd) {
                        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
                    }
                }
                Cmd::About => message(&about_text(), MB_ICONINFORMATION),
                Cmd::Help => message(cli::USAGE, MB_ICONINFORMATION),
                Cmd::HideSelf(hide) => {
                    with_app(|a| a.set_hide_self(hide));
                }
                Cmd::Enable(bits) => {
                    with_app(|a| a.set_flags(a.flags | bits));
                }
                Cmd::Disable(bits) => {
                    with_app(|a| a.set_flags(a.flags & !bits));
                }
                Cmd::Minimized(true, title) => {
                    let me = with_app(|a| a.hwnd).unwrap_or(null_mut());
                    for h in find_windows(&title, true).into_iter().filter(|h| *h != me) {
                        with_app(|a| a.minimize_to_tray(h));
                    }
                }
                Cmd::Minimized(false, title) => {
                    let needle = title.to_lowercase();
                    with_app(|a| {
                        let ids: Vec<u32> = a
                            .entries
                            .iter()
                            .filter(|e| unsafe { window_title(e.hwnd) }.to_lowercase().contains(&needle))
                            .map(|e| e.id)
                            .collect();
                        for id in ids {
                            a.restore_id(id);
                        }
                    });
                }
                Cmd::Topmost(mode, title) => {
                    for h in find_windows(&title, true) {
                        unsafe {
                            let on = match mode {
                                Toggle::On => true,
                                Toggle::Off => false,
                                Toggle::Toggle => !is_topmost(h),
                            };
                            set_topmost(h, on);
                        }
                    }
                }
                Cmd::Transparency(title, level) => {
                    for h in find_windows(&title, true) {
                        unsafe { set_transparency(h, level) };
                    }
                }
            }
        }
    }

    fn encode_args(args: &[String]) -> Vec<u16> {
        let mut v = Vec::new();
        for a in args {
            v.extend(a.encode_utf16());
            v.push(0);
        }
        v
    }

    fn decode_args(data: &[u16]) -> Vec<String> {
        data.split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    fn forward_to_running(hwnd: HWND, args: &[String]) {
        let data = encode_args(args);
        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_ARGS,
            cbData: (data.len() * 2) as u32,
            lpData: data.as_ptr() as *mut _,
        };
        unsafe {
            let mut r = 0usize;
            SendMessageTimeoutW(hwnd, WM_COPYDATA, 0, &cds as *const _ as LPARAM, SMTO_ABORTIFHUNG, 5000, &mut r);
        }
    }

    // -----------------------------------------------------------------------
    // Tray menus
    // -----------------------------------------------------------------------

    fn append(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str) {
        let t = wide(text);
        unsafe { AppendMenuW(menu, flags, id, t.as_ptr()) };
    }

    fn track(hwnd: HWND, menu: HMENU) -> usize {
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            cmd as usize
        }
    }

    fn show_main_menu(hwnd: HWND) {
        let Some((titles, flags)) = with_app(|a| {
            let titles: Vec<String> = a.entries.iter().map(|e| unsafe { window_title(e.hwnd) }).collect();
            (titles, a.flags)
        }) else {
            return;
        };
        let menu = unsafe { CreatePopupMenu() };
        for (i, t) in titles.iter().enumerate() {
            let t = if t.is_empty() { "(untitled)".to_string() } else { t.replace('&', "&&") };
            append(menu, MF_STRING, CMD_RESTORE_BASE + i, &format!("Restore: {t}"));
        }
        let grey = if titles.is_empty() { MF_GRAYED } else { 0 };
        append(menu, MF_STRING | grey, CMD_RESTORE_ALL, "&Restore all windows");
        append(menu, MF_SEPARATOR, 0, "");
        let exts = [
            (EXT_PRIORITY, "&Priority menu"),
            (EXT_TRANSPARENCY, "&Transparency menu"),
            (EXT_ALWAYS_ON_TOP, "Always On &Top menu"),
            (EXT_MINIMIZE_TO_TRAY, "Minimize To Tra&y menu"),
        ];
        for (bit, label) in exts {
            let check = if flags & bit != 0 { MF_CHECKED } else { MF_UNCHECKED };
            append(menu, MF_STRING | check, CMD_EXT_BASE + bit.trailing_zeros() as usize, label);
        }
        append(menu, MF_SEPARATOR, 0, "");
        append(menu, MF_STRING, CMD_HELP, "&Help");
        append(menu, MF_STRING, CMD_ABOUT, "&About");
        append(menu, MF_STRING, CMD_EXIT, "E&xit");

        match track(hwnd, menu) {
            0 => {}
            CMD_RESTORE_ALL => {
                with_app(|a| a.restore_all());
            }
            CMD_HELP => message(cli::USAGE, MB_ICONINFORMATION),
            CMD_ABOUT => message(&about_text(), MB_ICONINFORMATION),
            CMD_EXIT => unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            },
            c if (CMD_EXT_BASE..CMD_EXT_BASE + 4).contains(&c) => {
                let bit = 1u32 << (c - CMD_EXT_BASE);
                with_app(|a| a.set_flags(a.flags ^ bit));
            }
            c if c >= CMD_RESTORE_BASE => {
                with_app(|a| a.restore_at(c - CMD_RESTORE_BASE));
            }
            _ => {}
        }
    }

    fn show_entry_menu(hwnd: HWND, id: u32) {
        let menu = unsafe { CreatePopupMenu() };
        append(menu, MF_STRING | MF_DEFAULT, CMD_ENTRY_RESTORE, "&Restore");
        append(menu, MF_STRING, CMD_ENTRY_CLOSE, "&Close window");
        match track(hwnd, menu) {
            CMD_ENTRY_RESTORE => {
                with_app(|a| a.restore_id(id));
            }
            CMD_ENTRY_CLOSE => {
                with_app(|a| {
                    if let Some(i) = a.entries.iter().position(|e| e.id == id) {
                        let target = a.entries[i].hwnd;
                        a.restore_at(i);
                        unsafe { PostMessageW(target, WM_CLOSE, 0, 0) };
                    }
                });
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // Window procedure
    // -----------------------------------------------------------------------

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let (tray_msg, taskbar_created) =
            with_app(|a| (a.tray_msg, a.taskbar_created)).unwrap_or((u32::MAX, u32::MAX));

        if msg == tray_msg {
            with_app(|a| a.minimize_to_tray(wparam as HWND));
            return 0;
        }
        if msg == taskbar_created {
            with_app(|a| a.readd_icons());
            return 0;
        }
        match msg {
            WM_TRAY_NOTIFY => {
                let id = wparam as u32;
                let event = (lparam as u32) & 0xFFFF;
                if id == SELF_ICON_ID {
                    if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                        show_main_menu(hwnd);
                    }
                } else if event == WM_LBUTTONUP {
                    with_app(|a| a.restore_id(id));
                } else if event == WM_RBUTTONUP {
                    show_entry_menu(hwnd, id);
                }
                0
            }
            WM_COPYDATA => {
                let cds = &*(lparam as *const COPYDATASTRUCT);
                if cds.dwData != COPYDATA_ARGS || cds.lpData.is_null() {
                    return 0;
                }
                let data = std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2);
                let args = decode_args(data);
                // Run after SendMessage returns so the sender is not blocked by dialogs.
                match cli::parse(&args) {
                    Ok(cmds) => {
                        let h = hwnd;
                        PENDING.with(|p| p.borrow_mut().extend(cmds));
                        PostMessageW(h, WM_APP + 2, 0, 0);
                    }
                    Err(e) => {
                        PENDING_ERR.with(|p| *p.borrow_mut() = Some(e));
                        PostMessageW(hwnd, WM_APP + 2, 0, 0);
                    }
                }
                1
            }
            m if m == WM_APP + 2 => {
                if let Some(e) = PENDING_ERR.with(|p| p.borrow_mut().take()) {
                    message(&format!("{e}\n\n{}", cli::USAGE), MB_ICONWARNING);
                }
                let cmds: Vec<Cmd> = PENDING.with(|p| p.borrow_mut().drain(..).collect());
                execute(cmds);
                0
            }
            WM_TIMER => {
                if wparam == TIMER_PURGE {
                    with_app(|a| a.purge());
                }
                0
            }
            WM_ENDSESSION => {
                if wparam != 0 {
                    shutdown();
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                shutdown();
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    thread_local! {
        static PENDING: RefCell<Vec<Cmd>> = const { RefCell::new(Vec::new()) };
        static PENDING_ERR: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// Restore every window, remove icons, unhook and clean the system menus.
    fn shutdown() {
        let Some(app) = APP.with(|a| a.borrow_mut().take()) else {
            return;
        };
        let mut app = app;
        app.restore_all();
        app.remove_icon(SELF_ICON_ID);
        unsafe { KillTimer(app.hwnd, TIMER_PURGE) };
        close_helper32();
        drop(app.hook.take());
        for h in all_windows() {
            unsafe {
                let m = GetSystemMenu(h, FALSE);
                if !m.is_null() {
                    remove_items(m);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // 32-bit helper (hooks 32-bit processes on 64-bit Windows)
    // -----------------------------------------------------------------------

    fn find_helper32() -> HWND {
        let c = wide(HELPER_CLASS);
        unsafe { FindWindowExW(HWND_MESSAGE, null_mut(), c.as_ptr(), null()) }
    }

    fn start_helper32() {
        if !cfg!(target_pointer_width = "64") || !find_helper32().is_null() {
            return;
        }
        let path = exe_dir().join(HELPER32_EXE);
        if path.exists() {
            let _ = std::process::Command::new(path).arg("-helper32").spawn();
        }
    }

    fn close_helper32() {
        let h = find_helper32();
        if !h.is_null() {
            unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
        }
    }

    unsafe extern "system" fn helper_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_TIMER => {
                if find_main_window().is_null() {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn run_helper32() {
        unsafe {
            let hinst = GetModuleHandleW(null());
            let class = wide(HELPER_CLASS);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(helper_wndproc),
                hInstance: hinst,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), hinst, null());
            if hwnd.is_null() {
                return;
            }
            let hook = match HookLib::load() {
                Ok(h) => h,
                Err(_) => return,
            };
            SetTimer(hwnd, 1, 2000, None);
            message_loop();
            drop(hook);
        }
    }

    // -----------------------------------------------------------------------
    // Entry
    // -----------------------------------------------------------------------

    fn message_loop() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let cmds = match cli::parse(&args) {
            Ok(c) => c,
            Err(e) => {
                message(&format!("{e}\n\n{}", cli::USAGE), MB_ICONWARNING);
                return;
            }
        };
        if cmds.contains(&Cmd::Quiet) {
            QUIET.store(true, Ordering::Relaxed);
        }
        if cmds.contains(&Cmd::Helper32) {
            run_helper32();
            return;
        }

        // Already running: hand the command line over.
        let running = find_main_window();
        if !running.is_null() {
            if cmds.is_empty() {
                message("PowerMenu is already running.", MB_ICONINFORMATION);
            } else {
                forward_to_running(running, &args);
            }
            return;
        }
        if cmds.contains(&Cmd::Close) {
            return; // nothing to close
        }

        unsafe {
            let hinst = GetModuleHandleW(null());
            let class = wide(MAIN_CLASS);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinst,
                hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let title = wide("PowerMenu");
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                message("Cannot create the main window.", MB_ICONERROR);
                return;
            }

            let Some(config) = ConfigMapping::create(EXT_ALL) else {
                message("Cannot create the shared configuration.", MB_ICONERROR);
                DestroyWindow(hwnd);
                return;
            };

            let hook = match HookLib::load() {
                Ok(h) => h,
                Err(e) => {
                    message(&e, MB_ICONERROR);
                    DestroyWindow(hwnd);
                    return;
                }
            };

            let app = App {
                hwnd,
                hide_self: true,
                flags: EXT_ALL,
                config,
                entries: Vec::new(),
                next_id: SELF_ICON_ID,
                tray_msg: register_message(TRAY_MSG_NAME),
                taskbar_created: register_message("TaskbarCreated"),
                hook: Some(hook),
            };
            APP.with(|a| *a.borrow_mut() = Some(app));

            // The tray message comes from processes of any integrity level we hook.
            ChangeWindowMessageFilterEx(hwnd, register_message(TRAY_MSG_NAME), MSGFLT_ALLOW, null_mut());
            ChangeWindowMessageFilterEx(hwnd, register_message("TaskbarCreated"), MSGFLT_ALLOW, null_mut());

            let hide_self = cmds.iter().rev().find_map(|c| match c {
                Cmd::HideSelf(h) => Some(*h),
                _ => None,
            });
            with_app(|a| a.set_hide_self(hide_self.unwrap_or(false)));

            SetTimer(hwnd, TIMER_PURGE, 2000, None);
            start_helper32();

            let rest: Vec<Cmd> = cmds.into_iter().filter(|c| !matches!(c, Cmd::HideSelf(_))).collect();
            execute(rest);

            message_loop();
        }
    }
}
