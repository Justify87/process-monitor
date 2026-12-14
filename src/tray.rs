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
                    // If the posted queue is unavailable, the same-thread
                    // native modal owner can process its safe cancel button
                    // synchronously; never invoke the destructive button.
                    if PostMessageW(popup, WM_COMMAND, id as WPARAM, button as LPARAM) == 0 {
                        SendMessageW(popup, WM_COMMAND, id as WPARAM, button as LPARAM);
                    }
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
            DONE => {
                // Nested modal message loops can dispatch notifications.
                PENDING.with(|p| p.set(p.get() | 2));
                EndMenu(); cancel_modal(hwnd);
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
            msg if msg != 0 && msg == TASKBAR.load(Ordering::Relaxed) => {
                // The native broadcast itself already wakes this thread.
                // Do not enqueue a second restoration message.
                PENDING.with(|p| p.set(p.get() | 4));
                0
            }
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

// Native UI stays on the STA; only a bounded control request runs off it.
// A single on-demand worker suffices. No async runtime or permanent pool.
enum Control { Preferences, Quit(bool), BrowserFailure }
enum ControlReply { Preferences(Option<crate::desktop_session::DesktopPreferences>), Quit, BrowserFailure }
type ControlTask = thread::JoinHandle<Result<ControlReply>>;

fn start_control(endpoint: &str, action: Control) -> Result<ControlTask> {
    let endpoint = endpoint.to_owned();
    thread::Builder::new().name("tray-control".into()).spawn(move || {
        use crate::desktop_session;
        match action {
            Control::Preferences => desktop_session::preferences(&endpoint).map(ControlReply::Preferences),
            Control::Quit(stop) => desktop_session::request_exit(&endpoint, stop).map(|_| ControlReply::Quit),
            Control::BrowserFailure => {
                let _ = desktop_session::report_browser_failure(&endpoint);
                Ok(ControlReply::BrowserFailure)
            }
        }
    }).context("start tray control request")
}

fn request_control(owner: &TrayWindow, endpoint: &str, action: Control, task: &mut Option<ControlTask>) {
    if task.is_some() { return; }
    match start_control(endpoint, action) {
        Ok(worker) => *task = Some(worker),
        Err(error) => owner.error(&format!("Could not start Process Monitor request: {error:#}")),
    }
}

fn open(owner: &TrayWindow, url: &str, panel: Option<&str>, task: &mut Option<ControlTask>) {
    let target = match panel {
        Some(panel) => url.replacen("/#", &format!("/?view={panel}#"), 1),
        None => url.to_owned(),
    };
    if crate::desktop::open_browser(&target).is_err() {
        request_control(owner, url, Control::BrowserFailure, task);
        owner.error("Windows could not open the default browser. Process Monitor is still running. Check the browser association and use Open dashboard again from the tray.");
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
                if crate::config::tray_published(config) && let Ok((url, _process)) = crate::config::read_owned_endpoint(config) {
                    // A confirmed detach has already committed the old tray to
                    // exit. Never mistake its still-held lock for a live client.
                    let live = match owner_preferences(&url) {
                        Ok(OwnerPreferences::Desktop(_)) => ExitWaiter::open(&url).and_then(|event| event.signaled()).is_ok_and(|signaled| !signaled),
                        Ok(OwnerPreferences::Other) => true,
                        Ok(OwnerPreferences::Stopping) | Err(_) => false,
                    };
                    if live && crate::config::tray_published(config) {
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

enum Activation {
    Desktop {
        endpoint: String,
        process: std::os::windows::io::OwnedHandle,
        cold: bool,
        owner: TrayWindow,
        preferences: crate::desktop_session::DesktopPreferences,
        event: crate::desktop_session::ExitWaiter,
    },
    ExistingForeground(String),
}

/// Establish attachment before publishing tray readiness. A supervisor that
/// wins the shutdown race must release its real lock before a new one starts.
fn activate(config: &std::path::Path, separate: bool) -> Result<Option<Activation>> {
    use std::{process::{Command, Stdio}, time::{Duration, Instant}};
    use crate::desktop_session::{owner_preferences, request_attach, ExitWaiter, OwnerPreferences};
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut window = None;
    let mut started = false;
    let mut last_error = None;
    loop {
        let candidate = match crate::config::acquire(config) {
            Ok(lock) => {
                // Recovery is the initial user's modal interaction, before
                // any tray window or background workload is created.
                ensure!(!started, "background supervisor stopped during activation; open Process Monitor again");
                if !crate::desktop::recover_config(config)? { return Ok(None); }
                if window.is_none() { window = Some(TrayWindow::create()?); }
                drop(lock);
                let mut command = Command::new(std::env::current_exe()?);
                command.arg("--desktop-supervisor");
                if separate { command.arg("--separate"); }
                let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().context("start background supervisor")?;
                started = true;
                match crate::config::existing_owner(config) {
                    Ok((endpoint, handle)) => Some((endpoint, handle)),
                    Err(error) => {
                        let _ = child.try_wait();
                        return Err(error.context("background supervisor did not publish readiness"));
                    }
                }
            }
            Err(error) if crate::is_locked(&error) => match crate::config::read_owned_endpoint(config) {
                Ok(owner) => Some(owner),
                Err(error) => { last_error = Some(error); None }
            },
            Err(error) => return Err(error),
        };
        if let Some((endpoint, process)) = candidate {
            match owner_preferences(&endpoint) {
                Ok(OwnerPreferences::Other) => return Ok(Some(Activation::ExistingForeground(endpoint))),
                Ok(OwnerPreferences::Desktop(preferences)) => {
                    if window.is_none() { window = Some(TrayWindow::create()?); }
                    match ExitWaiter::open(&endpoint) {
                        Ok(event) => {
                            // Attach is idempotent and serialized against quit and
                            // idle shutdown by the supervisor's existing lock.
                            match request_attach(&endpoint) {
                                Ok(true) => return Ok(Some(Activation::Desktop {
                                    endpoint, process, cold: started, owner: window.take().expect("native tray created"),
                                    preferences, event,
                                })),
                                Ok(false) => {}
                                Err(error) => last_error = Some(error),
                            }
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
                Ok(OwnerPreferences::Stopping) => {}
                Err(error) => last_error = Some(error),
            }
        }
        if Instant::now() >= deadline {
            let context = "Process Monitor is starting or stopping; try opening it again.";
            return Err(last_error.unwrap_or_else(|| anyhow::anyhow!("activation deadline exceeded")).context(context));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The user-visible process owns only the tray and an attachment to the verified
/// supervisor. Killing this process does not close the supervisor's job handles.
pub fn run(config: PathBuf, launch_override: Option<bool>, separate: bool) -> Result<()> {
    use std::{os::windows::io::AsRawHandle, sync::Arc};
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{WaitForMultipleObjects, GetExitCodeProcess}};
    use crate::desktop_session::ExitEvent;
    let Some(tray_lock) = acquire_activation(&config, launch_override)? else { return Ok(()); };
    let _apartment = crate::desktop::Apartment::new()?;
    let (endpoint, process, cold, owner, preferences, event) = match activate(&config, separate)? {
        Some(Activation::Desktop { endpoint, process, cold, owner, preferences, event }) =>
            (endpoint, process, cold, owner, preferences, Arc::new(event)),
        Some(Activation::ExistingForeground(endpoint)) => {
            if launch_override != Some(false) && !crate::desktop::browser_suppressed() { crate::desktop::open_browser(&endpoint)?; }
            return Ok(());
        }
        None => return Ok(()),
    };
    let cancel = Arc::new(ExitEvent::anonymous()?);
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
        if result != WAIT_OBJECT_0 + 2 {
            if let Err(error) = crate::desktop::notify_window(window as HWND, DONE, 0) {
                // The outer loop also waits directly for this worker to exit.
                return outcome.and(Err(error.context("notify tray of supervisor completion")));
            }
        }
        outcome
    })?;
    let result = (|| -> Result<()> {
        // The exclusive tray lock also publishes attachment readiness. This is
        // separate from the supervisor's authenticated listener identity.
        use std::io::Write;
        let mut record = &tray_lock;
        writeln!(record, "{}", std::process::id())?;
        record.flush()?;
        let mut task: Option<ControlTask> = None;
        let launch = launch_override.unwrap_or(!cold || preferences.open_dashboard_on_launch);
        if launch && !crate::desktop::browser_suppressed() { open(&owner, &endpoint, None, &mut task); }
        let mut result = Ok(());
        let mut msg: MSG = unsafe { zeroed() };
        loop {
            let pending = PENDING.with(|p| { let bits = p.get(); p.set(0); bits });
            if pending & 2 != 0 { break; }
            if pending & 4 != 0 {
                if let Err(e) = owner.add_icon() { result = Err(e.context("restore notification icon")); break; }
            }
            let handles = [watcher.as_raw_handle(), task.as_ref().map(|t| t.as_raw_handle()).unwrap_or(null_mut())];
            match crate::desktop::wait_for_input(&handles[..if task.is_some() { 2 } else { 1 }]) {
                Ok(Some(0)) => break,
                Ok(Some(1)) => {
                    let reply = task.take().expect("completed tray control worker").join()
                        .map_err(|_| anyhow::anyhow!("tray control worker panicked")).and_then(|r| r);
                    if watcher.is_finished() || PENDING.with(|p| p.get() & 2 != 0) { break; }
                    match reply {
                        Ok(ControlReply::Preferences(Some(p))) => {
                            if owner.confirm_exit(p.stop_managed_on_exit)
                                && !watcher.is_finished() && !PENDING.with(|p| p.get() & 2 != 0) {
                                request_control(&owner, &endpoint, Control::Quit(p.stop_managed_on_exit), &mut task);
                            }
                        }
                        Ok(ControlReply::Preferences(None)) => owner.error("The desktop supervisor is no longer available."),
                        Ok(ControlReply::Quit | ControlReply::BrowserFailure) => {}
                        Err(error) => owner.error(&format!("Process Monitor request failed: {error:#}")),
                    }
                    continue;
                }
                Ok(None) => {}
                Ok(Some(_)) => unreachable!("unexpected native wait index"),
                Err(error) => { result = Err(error); break; }
            }
            if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 { continue; }
            if msg.message == WM_QUIT || watcher.is_finished() || PENDING.with(|p| p.get() & 2 != 0) { break; }
            if msg.hwnd == owner.hwnd {
                match msg.message {
                    DONE => break,
                    OPEN => {
                        if task.is_none() { open(&owner, &endpoint, None, &mut task); }
                        continue;
                    }
                    CLOSE_TRAY => { request_control(&owner, &endpoint, Control::Preferences, &mut task); continue; }
                    MENU => {
                        if task.is_some() { continue; }
                        let selected = owner.menu(msg.wParam);
                        // A supervisor exit may have cancelled the nested native
                        // menu pump. Do not execute a stale menu action afterward.
                        if watcher.is_finished() || PENDING.with(|p| p.get() & 2 != 0) { continue; }
                        match selected {
                            Ok(4) => request_control(&owner, &endpoint, Control::Preferences, &mut task),
                            Ok(id @ 1..=3) => open(&owner, &endpoint, match id { 2 => Some("settings"), 3 => Some("diagnostics"), _ => None }, &mut task),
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
        // A bounded in-flight request may finish independently; no worker
        // owns the HWND or the tray lock. Do not block native teardown on it.
        drop(task);
        result
    })();
    // Withdraw readiness before joining the watcher. Keep the actual lock
    // held until the native tray window and owned handles are torn down.
    let unpublish = tray_lock.set_len(0);
    cancel.signal()?;
    let worker = watcher.join().map_err(|_| anyhow::anyhow!("tray lifecycle watcher panicked"))?;
    result.and(worker).and(unpublish.map_err(Into::into))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_message_wait_remains_responsive_during_control_request() {
        use std::{io::{Read, Write}, net::TcpListener, os::windows::io::AsRawHandle, sync::mpsc, time::Duration};
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let token = crate::config::random_token().unwrap();
        let url = format!("http://{}/#{token}", listener.local_addr().unwrap());
        let (ready, accepted) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 256];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0 && request.len() < 4096);
                request.extend_from_slice(&buf[..n]);
            }
            ready.send(()).unwrap();
            // The real transport is outstanding until the test pumps a
            // native message. This is a controlled dependency, not a sleep.
            hold.recv_timeout(Duration::from_secs(4)).unwrap();
            socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let worker = start_control(&url, Control::Preferences).unwrap();
        accepted.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!worker.is_finished());
        const TEST_WAKE: u32 = WM_APP + 20;
        let mut msg: MSG = unsafe { zeroed() };
        // Force creation of this thread's queue, then inject one known
        // ordinary native message while the HTTP worker is still blocked.
        unsafe {
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            assert_ne!(PostThreadMessageW(GetCurrentThreadId(), TEST_WAKE, 0, 0), 0);
        }
        assert_eq!(crate::desktop::wait_for_input(&[worker.as_raw_handle()]).unwrap(), None);
        assert_ne!(unsafe { PeekMessageW(&mut msg, null_mut(), TEST_WAKE, TEST_WAKE, PM_REMOVE) }, 0);
        assert_eq!(msg.message, TEST_WAKE);
        assert!(!worker.is_finished());
        release.send(()).unwrap();
        assert!(matches!(worker.join().unwrap().unwrap(), ControlReply::Preferences(None)));
        server.join().unwrap();
    }
}
