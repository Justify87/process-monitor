//! Desktop supervisor session window and runtime ownership. No modal picker or tray.
use anyhow::{Result, ensure};
use std::{cell::RefCell, fs::File, mem::zeroed, os::windows::io::AsRawHandle, path::PathBuf, ptr::{null, null_mut}, thread};
use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

thread_local! {
    static STOP: RefCell<Option<watch::Sender<bool>>> = const { RefCell::new(None) };
}
fn request_stop() {
    STOP.with(|slot| {
        if let Some(tx) = slot.borrow().as_ref() { tx.send_replace(true); }
    });
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The invisible top-level window receives session broadcasts, but has no
    // tray, Explorer or native picker handlers.
    unsafe {
        match message {
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => { if wp != 0 { request_stop(); } 0 }
            WM_CLOSE => { request_stop(); 0 }
            WM_DESTROY => { PostQuitMessage(0); 0 }
            _ => DefWindowProcW(hwnd, message, wp, lp),
        }
    }
}

struct SupervisorWindow { hwnd: HWND }
impl SupervisorWindow {
    fn create() -> Result<Self> {
        let class: Vec<u16> = "ProcessMonitor.Supervisor".encode_utf16().chain(Some(0)).collect();
        let title: Vec<u16> = "Process Monitor".encode_utf16().chain(Some(0)).collect();
        unsafe {
            let instance = GetModuleHandleW(null());
            ensure!(!instance.is_null(), "get supervisor module");
            let mut wc: WNDCLASSW = zeroed();
            wc.hInstance = instance;
            wc.lpfnWndProc = Some(window_proc);
            wc.lpszClassName = class.as_ptr();
            ensure!(RegisterClassW(&wc) != 0, "register supervisor window: {}", std::io::Error::last_os_error());
            let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0,
                null_mut(), null_mut(), instance, null());
            ensure!(!hwnd.is_null(), "create supervisor window: {}", std::io::Error::last_os_error());
            Ok(Self { hwnd })
        }
    }
}
impl Drop for SupervisorWindow {
    fn drop(&mut self) { unsafe { DestroyWindow(self.hwnd); } }
}

pub fn run(config: PathBuf, lock: File, separate: bool) -> Result<()> {
    let _owner = SupervisorWindow::create()?;
    // Retain the exclusive owner lock through runtime and native window teardown.
    let runtime_lock = lock.try_clone()?;
    let (tx, mut rx) = watch::channel(false);
    STOP.with(|slot| *slot.borrow_mut() = Some(tx.clone()));
    let worker_stop = tx.clone();
    let picker = crate::picker::Client::new()?;
    let worker = thread::Builder::new().name("monitor-runtime".into()).spawn(move || {
        let result = (|| -> Result<()> {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            runtime.block_on(crate::web::run(&config, worker_stop, async move {
                if !*rx.borrow() { let _ = rx.changed().await; }
            }, |url, _| crate::config::record_url(&runtime_lock, url), || { runtime_lock.set_len(0)?; Ok(()) }, Some(picker), crate::web::Mode::Desktop { separate }))
        })();
        tracing::info!(success = result.is_ok(), "supervisor runtime exited");
        result
    })?;
    let mut result = Ok(());
    let mut msg: MSG = unsafe { zeroed() };
    loop {
        // The actual runtime thread handle is the authoritative completion signal.
        if worker.is_finished() { break; }
        match crate::desktop::wait_for_input(&[worker.as_raw_handle()]) {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(error) => { result = Err(error); break; }
        }
        // A sent-only wake may leave no posted message.
        if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 { continue; }
        if msg.message == WM_QUIT { break; }
        unsafe { TranslateMessage(&msg); DispatchMessageW(&msg); }
    }
    tx.send_replace(true);
    let worker_result = worker.join().map_err(|_| anyhow::anyhow!("monitor runtime panicked"))?;
    STOP.with(|slot| *slot.borrow_mut() = None);
    result.and(worker_result)
}

/// Pure desktop exit decision; callers serialize it with settings, actions
/// and reattachment under the existing manager lock. No shadow state.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExitDecision { RejectStale, Detach, Shutdown }

pub(crate) fn exit_decision(desktop: bool, saved_stop: bool, expected: Option<bool>, busy: bool) -> ExitDecision {
    let stop = !desktop || saved_stop;
    if expected.is_some_and(|expected| expected != stop) { ExitDecision::RejectStale }
    else if !stop && busy { ExitDecision::Detach }
    else { ExitDecision::Shutdown }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exit_decision_preserves_workloads_only_for_confirmed_desktop_detach() {
        use ExitDecision::*;
        assert_eq!(exit_decision(true, false, Some(false), true), Detach);
        assert_eq!(exit_decision(true, false, Some(false), false), Shutdown);
        assert_eq!(exit_decision(true, true, Some(true), true), Shutdown);
        assert_eq!(exit_decision(true, true, Some(false), true), RejectStale);
        assert_eq!(exit_decision(false, false, None, true), Shutdown);
        assert_eq!(exit_decision(true, false, None, true), Detach);
    }
}
