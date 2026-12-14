//! Native tray client and independent supervisor STA. The hidden HWND receives Explorer's
//! TaskbarCreated broadcast; native controls and STA COM stay on this thread.
use anyhow::{Context, Result, ensure};
use std::{cell::{Cell, RefCell}, ffi::OsStr, fs::File, mem::{size_of, zeroed},
    os::windows::ffi::OsStrExt, path::PathBuf, ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering}, thread};
use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM, POINT},
    System::{Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        LibraryLoader::GetModuleHandleW},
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
    static STOP: RefCell<Option<watch::Sender<bool>>> = const { RefCell::new(None) };
    static PENDING: Cell<u8> = const { Cell::new(0) };
    static MODAL_BUTTON: Cell<i32> = const { Cell::new(0) };
}

fn wide(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() }

fn stop() -> bool { STOP.with(|slot| { if let Some(tx) = slot.borrow().as_ref() { tx.send_replace(true); true } else { false } }) }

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
            WM_ENDSESSION => { if wp != 0 { if !stop() { PostQuitMessage(0); } EndMenu(); crate::picker::cancel_active(None); cancel_modal(hwnd); } 0 }
            crate::picker::CANCEL => { crate::picker::cancel_active(Some(wp)); 0 }
            DONE | RECREATE | crate::picker::REQUEST => {
                // Nested modal message loops can dispatch posted messages.
                // Retain notifications until the outer owner loop resumes.
                let bit = match message { DONE => 2, RECREATE => 4, _ => 8 };
                PENDING.with(|p| p.set(p.get() | bit));
                if message == DONE { EndMenu(); crate::picker::cancel_active(None); cancel_modal(hwnd); }
                0
            }
            WM_CLOSE => { if !stop() { PostMessageW(hwnd, CLOSE_TRAY, 0, 0); } EndMenu(); crate::picker::cancel_active(None); cancel_modal(hwnd); 0 }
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

struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        ensure!(hr >= 0, "initialize native desktop COM ({hr:#x})");
        Ok(Self)
    }
}
impl Drop for Apartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }

struct Owner { hwnd: HWND, icon: Option<NOTIFYICONDATAW> }
impl Owner {
    fn create(with_icon: bool) -> Result<Self> {
        let class = wide(if with_icon { "ProcessMonitor.DesktopOwner" } else { "ProcessMonitor.Supervisor" });
        let title = wide("Process Monitor");
        unsafe {
            // Explorer broadcasts TaskbarCreated to both top-level HWNDs,
            // but only the tray owns an icon and may request restoration.
            if with_icon {
                let taskbar = wide("TaskbarCreated");
                let msg = RegisterWindowMessageW(taskbar.as_ptr());
                ensure!(msg != 0, "register TaskbarCreated");
                TASKBAR.store(msg, Ordering::Relaxed);
            }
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
            if !with_icon { return Ok(Self { hwnd, icon: None }); }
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
            let owner = Self { hwnd, icon: Some(icon) };
            owner.add_icon()?;
            Ok(owner)
        }
    }
    fn add_icon(&self) -> Result<()> {
        let Some(mut data) = self.icon else { return Ok(()); };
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
    fn menu(&self, packed: WPARAM, ready: bool) -> Result<u32> {
        unsafe {
            let menu = CreatePopupMenu();
            ensure!(!menu.is_null(), "create tray menu");
            let mut result = Ok(0);
            for (id, label) in [(1, "Open dashboard"), (2, "Settings"), (3, "Diagnostics"), (4, "Exit Process Monitor")] {
                let label = wide(label);
                let flags = MF_STRING | if id != 4 && !ready { MF_GRAYED } else { 0 };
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
        if PENDING.with(|p| p.get() & 2 != 0) || STOP.with(|slot| slot.borrow().as_ref().is_some_and(|tx| *tx.borrow())) {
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
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe { if let Some(icon) = &self.icon { Shell_NotifyIconW(NIM_DELETE, icon); DestroyIcon(icon.hIcon); } DestroyWindow(self.hwnd); }
    }
}

fn open(owner: &Owner, url: &str, panel: Option<&str>) {
    let target = match panel {
        Some(panel) => url.replacen("/#", &format!("/?view={panel}#"), 1),
        None => url.to_owned(),
    };
    if crate::desktop::open_browser(&target).is_err() {
        let _ = crate::desktop_session::report_browser_failure(url);
        owner.error("Windows could not open the default browser. Process Monitor is still running. Check the browser association and use Open dashboard again from the tray.");
    }
}

pub fn supervise(config: PathBuf, lock: File, separate: bool) -> Result<()> {
    let _apartment = Apartment::new()?;
    let owner = Owner::create(false)?;
    let (tx, mut rx) = watch::channel(false);
    STOP.with(|slot| *slot.borrow_mut() = Some(tx.clone()));
    // HWND is an opaque handle; only this owner thread mutates its window.
    let window = owner.hwnd as usize;
    let worker_stop = tx.clone();
    let (picker, picker_rx) = crate::picker::channel(window);
    let worker = thread::Builder::new().name("monitor-runtime".into()).spawn(move || {
        let result = (|| -> Result<()> {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            runtime.block_on(crate::web::run(&config, worker_stop, async move {
                if !*rx.borrow() { let _ = rx.changed().await; }
            }, |url, _| crate::config::record_url(&lock, url), || { lock.set_len(0)?; Ok(()) }, Some(picker), crate::web::Mode::Desktop { separate }))
        })();
        unsafe { PostMessageW(window as HWND, DONE, 0, 0); }
        result
    })?;
    let mut result = Ok(());
    let mut msg: MSG = unsafe { zeroed() };
    loop {
        let pending = PENDING.with(|p| {
            let bits = p.get();
            let bit = if bits & 2 != 0 { 2 } else if bits & 8 != 0 { 8 } else { bits & 4 };
            p.set(bits & !bit);
            bit
        });
        let status = if pending != 0 {
            msg.hwnd = owner.hwnd;
            msg.message = match pending { 2 => DONE, 4 => RECREATE, _ => crate::picker::REQUEST };
            1
        } else { unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } };
        if status <= 0 {
            if status < 0 { result = Err(std::io::Error::last_os_error().into()); }
            break;
        }
        if msg.hwnd == owner.hwnd {
            match msg.message {
                DONE => break,
                // Consume an irrelevant notification rather than dispatching
                // it back to window_proc and re-arming its pending bit.
                RECREATE => continue,
                crate::picker::REQUEST => {
                    if let Ok(request) = picker_rx.try_recv() {
                        // Drop the watch read guard before entering COM's modal pump;
                        // shutdown must be able to publish while the dialog is open.
                        let stopping = *tx.borrow();
                        crate::picker::handle(owner.hwnd, request, stopping);
                    }
                    continue;
                }
                crate::picker::CANCEL => { crate::picker::cancel_active(Some(msg.wParam)); continue; }
                _ => {}
            }
        }
        unsafe { TranslateMessage(&msg); DispatchMessageW(&msg); }
    }
    tx.send_replace(true);
    let worker_result = worker.join().map_err(|_| anyhow::anyhow!("monitor runtime panicked"))?;
    STOP.with(|slot| *slot.borrow_mut() = None);
    result.and(worker_result)
}

fn request_exit(owner: &Owner, config: &std::path::Path, endpoint: &str) {
    match crate::config::Config::load(config) {
        Ok(config) if owner.confirm_exit(config.stop_managed_on_exit) => {
            if let Err(e) = crate::desktop_session::request_exit(endpoint, config.stop_managed_on_exit) {
                owner.error(&format!("Could not exit Process Monitor: {e:#}"));
            }
        }
        Ok(_) => {}
        Err(e) => owner.error(&format!("Could not read the saved exit preference: {e:#}")),
    }
}

/// The user-visible process owns only the tray and an attachment to the verified
/// supervisor. Killing this process does not close the supervisor's job handles.
pub fn run(config: PathBuf, launch_override: Option<bool>, separate: bool) -> Result<()> {
    use std::{os::windows::io::AsRawHandle, process::{Command, Stdio}, sync::Arc};
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{WaitForMultipleObjects, GetExitCodeProcess}};
    use crate::desktop_session::ExitEvent;
    let tray_lock = match crate::config::acquire_tray(&config) {
        Ok(lock) => lock,
        Err(e) if crate::is_locked(&e) => {
            let url = crate::config::existing_url(&config)?;
            if launch_override != Some(false) && !crate::desktop::browser_suppressed() { crate::desktop::open_browser(&url)?; }
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let mut child = None;
    let cold = match crate::config::acquire(&config) {
        Ok(lock) => {
            if !crate::desktop::recover_config(&config)? { return Ok(()); }
            drop(lock);
            true
        }
        Err(e) if crate::is_locked(&e) => false,
        Err(e) => return Err(e),
    };
    let _apartment = Apartment::new()?;
    let owner = Owner::create(true)?;
    if cold {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg("--desktop-supervisor");
        if separate { command.arg("--separate"); }
        child = Some(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().context("start background supervisor")?);
    }
    let (endpoint, process) = match crate::config::existing_owner(&config) {
        Ok(owner) => owner,
        Err(error) => {
            if let Some(child) = child.as_mut() { let _ = child.try_wait(); }
            return Err(error.context("background supervisor did not publish readiness"));
        }
    };
    let event = match ExitEvent::open(&endpoint) {
        Ok(event) => Arc::new(event),
        // A foreground CLI owner has no desktop lifecycle event. Keep the
        // existing behavior of opening its verified dashboard instead.
        Err(e) if !cold && e.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(2)) => {
            if launch_override != Some(false) && !crate::desktop::browser_suppressed() { crate::desktop::open_browser(&endpoint)?; }
            return Ok(());
        }
        Err(e) => return Err(e),
    };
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
    // The exclusive tray lock also publishes attachment readiness. This is
    // separate from the supervisor's authenticated listener identity.
    use std::io::Write;
    let mut record = &tray_lock;
    writeln!(record, "{}", std::process::id())?;
    record.flush()?;
    let launch = launch_override.unwrap_or(if cold { crate::config::Config::load(&config).map(|c| c.open_dashboard_on_launch).unwrap_or(false) } else { true });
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
                CLOSE_TRAY => { request_exit(&owner, &config, &endpoint); continue; }
                MENU => {
                    match owner.menu(msg.wParam, true) {
                        Ok(4) => request_exit(&owner, &config, &endpoint),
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
    cancel.signal()?;
    let worker = watcher.join().map_err(|_| anyhow::anyhow!("tray lifecycle watcher panicked"))?;
    tray_lock.set_len(0)?;
    result.and(worker)
}
