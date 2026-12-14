//! Desktop supervisor STA and runtime ownership. No notification-area integration.
use anyhow::{Result, ensure};
use std::{cell::{Cell, RefCell}, fs::File, mem::zeroed, os::windows::io::AsRawHandle, path::PathBuf, ptr::{null, null_mut}, thread};
use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const DONE: u32 = WM_APP + 3;
thread_local! {
    static STOP: RefCell<Option<watch::Sender<bool>>> = const { RefCell::new(None) };
    static PENDING: Cell<u8> = const { Cell::new(0) };
}
fn request_stop() {
    STOP.with(|slot| {
        if let Some(tx) = slot.borrow().as_ref() { tx.send_replace(true); }
    });
    crate::picker::cancel_active(None);
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The invisible top-level window receives session broadcasts, but has no
    // tray or Explorer handlers. Native picker modal loops can dispatch these.
    unsafe {
        match message {
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => { if wp != 0 { request_stop(); } 0 }
            WM_CLOSE => { request_stop(); 0 }
            WM_DESTROY => { PostQuitMessage(0); 0 }
            DONE => {
                PENDING.with(|p| p.set(p.get() | 1));
                crate::picker::cancel_active(None);
                0
            }
            crate::picker::REQUEST => { PENDING.with(|p| p.set(p.get() | 2)); 0 }
            crate::picker::CANCEL => { crate::picker::cancel_active(Some(wp)); 0 }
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

// Wake the STA even when the runtime worker unwinds; no second owner or poller.
struct RuntimeDone { window: usize, stop: watch::Sender<bool> }
impl Drop for RuntimeDone {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if let Err(error) = crate::desktop::notify_window(self.window as HWND, DONE, 0) {
            tracing::error!(%error, "could not notify supervisor STA of runtime completion");
        }
    }
}

pub fn run(config: PathBuf, lock: File, separate: bool) -> Result<()> {
    let _apartment = crate::desktop::Apartment::new()?;
    let owner = SupervisorWindow::create()?;
    // Retain the exclusive owner lock through runtime and native window teardown.
    let runtime_lock = lock.try_clone()?;
    let (tx, mut rx) = watch::channel(false);
    STOP.with(|slot| *slot.borrow_mut() = Some(tx.clone()));
    // HWND is an opaque handle; only this owner thread mutates its window.
    let window = owner.hwnd as usize;
    let worker_stop = tx.clone();
    let (picker, picker_rx) = crate::picker::channel(window);
    let worker = thread::Builder::new().name("monitor-runtime".into()).spawn(move || {
        let _done = RuntimeDone { window, stop: worker_stop.clone() };
        let result = (|| -> Result<()> {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            runtime.block_on(crate::web::run(&config, worker_stop, async move {
                if !*rx.borrow() { let _ = rx.changed().await; }
            }, |url, _| crate::config::record_url(&runtime_lock, url), || { runtime_lock.set_len(0)?; Ok(()) }, Some(picker), crate::web::Mode::Desktop { separate }))
        })();
        result
    })?;
    let mut result = Ok(());
    let mut msg: MSG = unsafe { zeroed() };
    loop {
        let pending = PENDING.with(|p| {
            let bits = p.get();
            let bit = if bits & 1 != 0 { 1 } else { bits & 2 };
            p.set(bits & !bit);
            bit
        });
        let status = if pending != 0 {
            msg.hwnd = owner.hwnd;
            msg.message = if pending == 1 { DONE } else { crate::picker::REQUEST };
            1
        } else {
            match crate::desktop::wait_for_input(&[worker.as_raw_handle()]) {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(error) => { result = Err(error); break; }
            }
            // PeekMessage also dispatches cross-thread sent notifications.
            if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 { continue; }
            1
        };
        if status <= 0 || msg.message == WM_QUIT { break; }
        if msg.hwnd == owner.hwnd {
            match msg.message {
                DONE => break,
                crate::picker::REQUEST => {
                    if let Some(request) = picker_rx.take() {
                        crate::picker::handle(owner.hwnd, request, &tx);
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
