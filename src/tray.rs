//! Native tray client only. The supervisor owns all managed workloads.
use anyhow::{Context, Result, ensure};
use std::{cell::Cell, ffi::OsStr, mem::{size_of, zeroed},
    os::windows::ffi::OsStrExt, path::PathBuf, ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering}, thread};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM, POINT},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::{Shell_NotifyIconW, NOTIFYICONDATAW, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
        NIF_MESSAGE, NIF_ICON, NIF_TIP, NIF_SHOWTIP, NIN_SELECT, NOTIFYICON_VERSION_4},
        WindowsAndMessaging::*},
};

const TRAY: u32 = WM_APP + 1;
const DONE: u32 = WM_APP + 3;
const RECREATE: u32 = WM_APP + 4;
const OPEN: u32 = WM_APP + 5;
const MENU: u32 = WM_APP + 6;
const CLOSE_TRAY: u32 = WM_APP + 9;
static TASKBAR: AtomicU32 = AtomicU32::new(0);
thread_local! {
    static PENDING: Cell<u8> = const { Cell::new(0) };
    static MODAL_BUTTON: Cell<i32> = const { Cell::new(0) };
}

fn wide(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() }

// Close only a message box owned by this HWND, using its non-destructive
// button. DONE can arrive in the native modal pump before the outer loop.
fn cancel_modal(hwnd: HWND) {
    MODAL_BUTTON.with(|id| {
        let id = id.get();
        if id == 0 { return; }
        unsafe {
            let popup = GetWindow(hwnd, GW_ENABLEDPOPUP);
            if !popup.is_null() && popup != hwnd && GetWindow(popup, GW_OWNER) == hwnd {
                let button = GetDlgItem(popup, id);
                if !button.is_null() {
                    PostMessageW(popup, WM_COMMAND, id as WPARAM, button as LPARAM);
                }
            }
        }
    });
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // No Rust state pointer is borrowed across nested native message loops.
    // Modal UI can dispatch window messages reentrantly.
    unsafe {
        match message {
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => { if wp != 0 { PENDING.with(|p| p.set(p.get() | 2)); PostQuitMessage(0); EndMenu(); cancel_modal(hwnd); } 0 }
            DONE | RECREATE => {
                // Nested modal message loops can dispatch posted messages.
                // Retain notifications until the outer owner loop resumes.
                let bit = if message == DONE { 2 } else { 4 };
                PENDING.with(|p| p.set(p.get() | bit));
                if message == DONE { EndMenu(); cancel_modal(hwnd); }
                0
            }
            WM_CLOSE => { PostMessageW(hwnd, CLOSE_TRAY, 0, 0); EndMenu(); cancel_modal(hwnd); 0 }
            WM_DESTROY => { PostQuitMessage(0); 0 }
            TRAY => {
                match (lp as u32) & 0xffff {
                    NIN_SELECT | 1025 /* NIN_KEYSELECT */ => { PostMessageW(hwnd, OPEN, 0, 0); }
                    WM_CONTEXTMENU => { PostMessageW(hwnd, MENU, wp, 0); }
                    _ => {}
                }
                0
            }
            msg if msg != 0 && msg == TASKBAR.load(Ordering::Relaxed) => { PostMessageW(hwnd, RECREATE, 0, 0); 0 }
            _ => DefWindowProcW(hwnd, message, wp, lp),
        }
    }
}

struct TrayWindow { hwnd: HWND, icon: NOTIFYICONDATAW }
impl TrayWindow {
    fn create() -> Result<Self> {
        let class = wide("ProcessMonitor.DesktopOwner");
        let title = wide("Process Monitor");
        unsafe {
            let taskbar = wide("TaskbarCreated");
            let msg = RegisterWindowMessageW(taskbar.as_ptr());
            ensure!(msg != 0, "register TaskbarCreated");
            TASKBAR.store(msg, Ordering::Relaxed);
            let instance = GetModuleHandleW(null());
            ensure!(!instance.is_null(), "get desktop module");
            let mut wc: WNDCLASSW = zeroed();
            wc.hInstance = instance;
            wc.lpfnWndProc = Some(window_proc);
            wc.lpszClassName = class.as_ptr();
            ensure!(RegisterClassW(&wc) != 0, "register native desktop window: {}", std::io::Error::last_os_error());
            let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0,
                null_mut(), null_mut(), instance, null());
            ensure!(!hwnd.is_null(), "create native desktop window: {}", std::io::Error::last_os_error());
            let mut icon: NOTIFYICONDATAW = zeroed();
            icon.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            icon.hWnd = hwnd;
            icon.uID = 1;
            icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            icon.uCallbackMessage = TRAY;
            // Load the embedded group at the actual small-icon system metric. Unlike
            // LoadIconMetric this does not introduce a Common Controls v6 manifest dependency.
            icon.hIcon = LoadImageW(instance, 101usize as *const u16, IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), 0) as HICON;
            if icon.hIcon.is_null() {
                let error = std::io::Error::last_os_error();
                DestroyWindow(hwnd);
                anyhow::bail!("embedded Process Monitor tray icon unavailable: {error}");
            }
            icon.szTip[..title.len()].copy_from_slice(&title);
            let owner = Self { hwnd, icon };
            owner.add_icon()?;
            Ok(owner)
        }
    }
    fn add_icon(&self) -> Result<()> {
        let mut data = self.icon;
        unsafe {
            ensure!(Shell_NotifyIconW(NIM_ADD, &data) != 0, "Windows notification area unavailable");
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if Shell_NotifyIconW(NIM_SETVERSION, &data) == 0 {
                Shell_NotifyIconW(NIM_DELETE, &data);
                anyhow::bail!("Windows notification icon version could not be set");
            }
        }
        Ok(())
    }
    fn menu(&self, packed: WPARAM) -> Result<u32> {
        unsafe {
            let menu = CreatePopupMenu();
            ensure!(!menu.is_null(), "create tray menu");
            let mut result = Ok(0);
            for (id, label) in [(1, "Open dashboard"), (2, "Settings"), (3, "Diagnostics"), (4, "Exit Process Monitor")] {
                let label = wide(label);
                let flags = MF_STRING;
                if AppendMenuW(menu, flags, id, label.as_ptr()) == 0 {
                    result = Err(anyhow::anyhow!("create tray menu entry"));
                    break;
                }
            }
            if result.is_ok() {
                let mut point = POINT { x: (packed as u16 as i16) as i32, y: ((packed >> 16) as u16 as i16) as i32 };
                if point.x == -1 && point.y == -1 { GetCursorPos(&mut point); }
                SetForegroundWindow(self.hwnd);
                result = Ok(TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    point.x, point.y, 0, self.hwnd, null()) as u32);
                PostMessageW(self.hwnd, WM_NULL, 0, 0);
            }
            DestroyMenu(menu);
            result
        }
    }
    fn message(&self, text: &str, flags: u32, cancel_button: i32) -> i32 {
        if PENDING.with(|p| p.get() & 2 != 0) {
            return cancel_button;
        }
        let title = wide("Process Monitor");
        let text = wide(text);
        MODAL_BUTTON.with(|id| id.set(cancel_button));
        let result = unsafe { MessageBoxW(self.hwnd, text.as_ptr(), title.as_ptr(), flags) };
        MODAL_BUTTON.with(|id| id.set(0));
        result
    }
    fn confirm_exit(&self, stop: bool) -> bool {
        let text = if stop { "Exit Process Monitor and stop all managed applications?" }
            else { "Exit Process Monitor? Managed applications will keep running in the background. Reopen Process Monitor to manage them again." };
        self.message(&format!("{text}\n\nUnsaved browser settings are not applied."),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2, IDNO) == IDYES
    }
    fn error(&self, text: &str) {
        self.message(text, MB_OK | MB_ICONERROR, IDOK);
    }
}
impl Drop for TrayWindow {
    fn drop(&mut self) {
        unsafe { Shell_NotifyIconW(NIM_DELETE, &self.icon); DestroyIcon(self.icon.hIcon); DestroyWindow(self.hwnd); }
    }
}

fn open(owner: &TrayWindow, url: &str, panel: Option<&str>) {
    let target = match panel {
        Some(panel) => url.replacen("/#", &format!("/?view={panel}#"), 1),
        None => url.to_owned(),
    };
    if crate::desktop::open_browser(&target).is_err() {
        let _ = crate::desktop_session::report_browser_failure(url);
        owner.error("Windows could not open the default browser. Process Monitor is still running. Check the browser association and use Open dashboard again from the tray.");
    }
}

fn request_exit(owner: &TrayWindow, endpoint: &str) {
    match crate::desktop_session::preferences(endpoint) {
        Ok(Some(preferences)) if owner.confirm_exit(preferences.stop_managed_on_exit) => {
            if let Err(e) = crate::desktop_session::request_exit(endpoint, preferences.stop_managed_on_exit) {
                owner.error(&format!("Could not exit Process Monitor: {e:#}"));
            }
        }
        Ok(Some(_)) => {}
        Ok(None) => owner.error("The desktop supervisor is no longer available."),
        Err(e) => owner.error(&format!("Could not read the current exit preference: {e:#}")),
    }
}

/// Only explicit activation waits for a changing owner. The existing lock
/// grants authority; endpoint lookup failure never grants ownership.
fn acquire_activation(config: &std::path::Path, launch_override: Option<bool>) -> Result<Option<std::fs::File>> {
    use crate::desktop_session::{ExitWaiter, OwnerPreferences, owner_preferences};
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match crate::config::acquire_tray(config) {
            Ok(lock) => return Ok(Some(lock)),
            Err(e) if crate::is_locked(&e) => {
                if let Ok((url, _process)) = crate::config::read_owned_endpoint(config) {
                    // A confirmed detach has already committed the old tray to
                    // exit. Never mistake its still-held lock for a live client.
                    let live = match owner_preferences(&url) {
                        Ok(OwnerPreferences::Desktop(_)) => !ExitWaiter::open(&url)?.signaled()?,
                        Ok(OwnerPreferences::Other) => true,
                        Ok(OwnerPreferences::Stopping) | Err(_) => false,
                    };
                    if live {
                        if launch_override != Some(false) && !crate::desktop::browser_suppressed() {
                            crate::desktop::open_browser(&url)?;
                        }
                        return Ok(None);
                    }
                }
            }
            Err(e) => return Err(e),
        }
        ensure!(Instant::now() < deadline, "Process Monitor is starting or stopping; try opening it again.");
        thread::sleep(Duration::from_millis(50));
    }
}

fn activate(config: &std::path::Path, separate: bool) -> Result<Option<(String, std::os::windows::io::OwnedHandle, bool, TrayWindow)>> {
    use std::{process::{Command, Stdio}, time::{Duration, Instant}};
    use crate::desktop_session::{owner_preferences, OwnerPreferences};
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match crate::config::acquire(config) {
            Ok(lock) => {
                // Recovery is the initial user's modal interaction, before
                // any tray window or background workload is created.
                if !crate::desktop::recover_config(config)? { return Ok(None); }
                let owner = TrayWindow::create()?;
                drop(lock);
                let mut command = Command::new(std::env::current_exe()?);
                command.arg("--desktop-supervisor");
                if separate { command.arg("--separate"); }
                let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().context("start background supervisor")?;
                return match crate::config::existing_owner(config) {
                    Ok((endpoint, handle)) => Ok(Some((endpoint, handle, true, owner))),
                    Err(error) => {
                        let _ = child.try_wait();
                        Err(error.context("background supervisor did not publish readiness"))
                    }
                };
            }
            Err(error) if crate::is_locked(&error) => {
                if let Ok((endpoint, handle)) = crate::config::read_owned_endpoint(config) {
                    match owner_preferences(&endpoint) {
                        Ok(OwnerPreferences::Desktop(_) | OwnerPreferences::Other) =>
                            return Ok(Some((endpoint, handle, false, TrayWindow::create()?))),
                        Ok(OwnerPreferences::Stopping) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            Err(error) => return Err(error),
        }
        ensure!(Instant::now() < deadline, "Process Monitor is starting or stopping; try opening it again.");
        thread::sleep(Duration::from_millis(50));
    }
}

/// The user-visible process owns only the tray and an attachment to the verified
/// supervisor. Killing this process does not close the supervisor's job handles.
pub fn run(config: PathBuf, launch_override: Option<bool>, separate: bool) -> Result<()> {
    use std::{os::windows::io::AsRawHandle, sync::Arc};
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{WaitForMultipleObjects, GetExitCodeProcess}};
    use crate::desktop_session::{ExitEvent, ExitWaiter};
    let Some(tray_lock) = acquire_activation(&config, launch_override)? else { return Ok(()); };
    let _apartment = crate::desktop::Apartment::new()?;
    let Some((endpoint, process, cold, owner)) = activate(&config, separate)? else { return Ok(()); };
    let Some(preferences) = crate::desktop_session::preferences(&endpoint)? else {
        if launch_override != Some(false) && !crate::desktop::browser_suppressed() { crate::desktop::open_browser(&endpoint)?; }
        return Ok(());
    };
    let event = Arc::new(ExitWaiter::open(&endpoint)?);
    let cancel = Arc::new(ExitEvent::anonymous()?);
    crate::desktop_session::request_attach(&endpoint)?;
    // The verified process handle is also waitable; a crashed supervisor
    // must not leave a stale tray. No periodic IPC or PID-based adoption.
    let watcher_event = event.clone();
    let watcher_cancel = cancel.clone();
    let window = owner.hwnd as usize;
    let watcher = thread::Builder::new().name("tray-lifecycle".into()).spawn(move || {
        let handles = [process.as_raw_handle(), watcher_event.raw(), watcher_cancel.raw()];
        let result = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, u32::MAX) };
        let outcome = if result == WAIT_OBJECT_0 {
            let mut code = 1;
            if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 || code != 0 {
                Err(anyhow::anyhow!("background supervisor exited with code {code}"))
            } else { Ok(()) }
        } else if result == WAIT_OBJECT_0 + 1 || result == WAIT_OBJECT_0 + 2 { Ok(()) }
        else { Err(std::io::Error::last_os_error().into()) };
        if result != WAIT_OBJECT_0 + 2 { unsafe { PostMessageW(window as HWND, DONE, 0, 0); } }
        outcome
    })?;
    let result = (|| -> Result<()> {
        // The exclusive tray lock also publishes attachment readiness. This is
        // separate from the supervisor's authenticated listener identity.
        use std::io::Write;
        let mut record = &tray_lock;
        writeln!(record, "{}", std::process::id())?;
        record.flush()?;
        let launch = launch_override.unwrap_or(!cold || preferences.open_dashboard_on_launch);
        if launch && !crate::desktop::browser_suppressed() { open(&owner, &endpoint, None); }
        let mut result = Ok(());
        let mut msg: MSG = unsafe { zeroed() };
        loop {
            let pending = PENDING.with(|p| { let bits = p.get(); p.set(0); bits });
            if pending & 2 != 0 { break; }
            if pending & 4 != 0 {
                if let Err(e) = owner.add_icon() { result = Err(e.context("restore notification icon")); break; }
            }
            let status = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if status <= 0 {
                if status < 0 { result = Err(std::io::Error::last_os_error().into()); }
                break;
            }
            if msg.hwnd == owner.hwnd {
                match msg.message {
                    DONE => break,
                    RECREATE => { if let Err(e) = owner.add_icon() { result = Err(e); break; } continue; }
                    OPEN => { open(&owner, &endpoint, None); continue; }
                    CLOSE_TRAY => { request_exit(&owner, &endpoint); continue; }
                    MENU => {
                        let selected = owner.menu(msg.wParam);
                        // A supervisor exit may have cancelled the nested native
                        // menu pump. Do not execute a stale menu action afterward.
                        if PENDING.with(|p| p.get() & 2 != 0) { continue; }
                        match selected {
                            Ok(4) => request_exit(&owner, &endpoint),
                            Ok(id @ 1..=3) => open(&owner, &endpoint, match id { 2 => Some("settings"), 3 => Some("diagnostics"), _ => None }),
                            Err(e) => owner.error(&format!("Could not open tray menu: {e:#}")),
                            _ => {}
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            unsafe { TranslateMessage(&msg); DispatchMessageW(&msg); }
        }
        result
    })();
    cancel.signal()?;
    let worker = watcher.join().map_err(|_| anyhow::anyhow!("tray lifecycle watcher panicked"))?;
    tray_lock.set_len(0)?;
    result.and(worker)
}
