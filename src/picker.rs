//! Narrow STA bridge for the native common item dialog. No generic RPC,
//! arbitrary path access, or UI dependencies in foreground/service mode.
use anyhow::{Context, Result, ensure};
use std::{cell::Cell, ffi::{c_void, OsString}, os::windows::ffi::OsStringExt,
    path::PathBuf, ptr::null_mut, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, Mutex}};
use tokio::sync::{Semaphore, OwnedSemaphorePermit, oneshot};
use windows_sys::{core::GUID, Win32::{
    Foundation::HWND, System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
    UI::{Shell::{FileOpenDialog, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST,
        FOS_FILEMUSTEXIST, FOS_PICKFOLDERS, FOS_DONTADDTORECENT, SIGDN_FILESYSPATH},
        WindowsAndMessaging::WM_APP},
}};

pub const REQUEST: u32 = WM_APP + 7;
pub const CANCEL: u32 = WM_APP + 8;
const CANCELLED: i32 = 0x800704C7u32 as i32;
const IID_FILE_DIALOG: GUID = GUID::from_u128(0x42f85136_db7e_439c_85f1_e4075d135fc8);

#[derive(Clone, Copy)]
pub enum Kind { File, Folder }
pub enum Error { Busy, Unavailable, Native(anyhow::Error) }

pub struct Request {
    id: usize,
    kind: Kind,
    reply: oneshot::Sender<Result<Option<String>>>,
    cancelled: Arc<AtomicBool>,
    // Retained by the owner even if the HTTP caller disconnects during Show.
    _permit: OwnedSemaphorePermit,
}
#[derive(Clone)]
pub struct Client {
    hwnd: usize,
    inbox: Arc<Mutex<Option<Request>>>,
    sequence: Arc<AtomicUsize>,
    one: Arc<Semaphore>,
}
pub struct Inbox(Arc<Mutex<Option<Request>>>);
impl Inbox {
    pub fn take(&self) -> Option<Request> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}
pub fn channel(hwnd: usize) -> (Client, Inbox) {
    // At most one native interaction is admitted. A single slot lets a failed
    // notification withdraw its unconsumed request and release the permit.
    let inbox = Arc::new(Mutex::new(None));
    (Client { hwnd, inbox: inbox.clone(), sequence: Arc::new(AtomicUsize::new(1)),
        one: Arc::new(Semaphore::new(1)) }, Inbox(inbox))
}
struct Cancellation { hwnd: usize, id: usize, cancelled: Arc<AtomicBool>, armed: bool }
impl Drop for Cancellation {
    fn drop(&mut self) {
        if self.armed {
            // Publish cancellation before waking the STA. The modal message
            // may be dispatched while COM is still preparing the dialog.
            self.cancelled.store(true, Ordering::Release);
            if let Err(error) = crate::desktop::notify_window(self.hwnd as HWND, CANCEL, self.id) {
                tracing::warn!(%error, "could not notify native picker cancellation");
            }
        }
    }
}
impl Client {
    pub fn reserve_native(&self) -> std::result::Result<OwnedSemaphorePermit, Error> {
        self.one.clone().try_acquire_owned().map_err(|_| Error::Busy)
    }
    pub async fn pick(&self, kind: Kind) -> std::result::Result<Option<String>, Error> {
        let permit = self.reserve_native()?;
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (reply, result) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut cancel = Cancellation { hwnd: self.hwnd, id, cancelled: cancelled.clone(), armed: true };
        {
            let mut slot = self.inbox.lock().map_err(|_| Error::Unavailable)?;
            if slot.is_some() { return Err(Error::Busy); }
            *slot = Some(Request { id, kind, reply, cancelled, _permit: permit });
        }
        if let Err(error) = crate::desktop::notify_window(self.hwnd as HWND, REQUEST, 0) {
            cancel.cancelled.store(true, Ordering::Release);
            let mut slot = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_ref().is_some_and(|request| request.id == id) { slot.take(); }
            tracing::error!(%error, "could not wake native picker owner");
            return Err(Error::Unavailable);
        }
        let result = result.await.map_err(|_| Error::Unavailable)?;
        cancel.armed = false;
        result.map_err(Error::Native)
    }
}

// windows-sys deliberately exposes COM as raw pointers. These are the exact
// IUnknown / IModalWindow / IFileDialog and IShellItem ABI prefixes from the
// Windows SDK, cross-checked against the generated windows-rs vtables.
// Only invoked slots are typed; the unused entries retain their pointer size.
#[repr(C)]
struct Unknown {
    query: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}
#[repr(C)]
struct Filter { name: *const u16, spec: *const u16 }
#[repr(C)]
struct DialogVtbl {
    base: Unknown,
    show: unsafe extern "system" fn(*mut c_void, HWND) -> i32,
    set_types: unsafe extern "system" fn(*mut c_void, u32, *const Filter) -> i32,
    before_options: [usize; 4],
    set_options: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    before_title: [usize; 7],
    set_title: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    set_ok_label: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    set_filename_label: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    get_result: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    before_close: [usize; 2],
    close: unsafe extern "system" fn(*mut c_void, i32) -> i32,
}
#[repr(C)]
struct ItemVtbl {
    base: Unknown,
    bind: usize,
    parent: usize,
    get_name: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> i32,
}
struct Com(*mut c_void);
impl Com {
    fn vtable<T>(&self) -> &T {
        // Only used with the documented interface corresponding to this owned
        // COM pointer. All calls and releases occur in the owner STA.
        unsafe { &**self.0.cast::<*const T>() }
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { (self.vtable::<Unknown>().release)(self.0); }
    }
}
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
fn hr(value: i32, context: &str) -> Result<()> {
    ensure!(value >= 0, "{context} ({value:#x})");
    Ok(())
}

thread_local! {
    static ACTIVE: Cell<Option<(usize, *mut c_void)>> = const { Cell::new(None) };
}
struct Active;
impl Drop for Active { fn drop(&mut self) { ACTIVE.with(|a| a.set(None)); } }

// Called by the owner window procedure, including while Show's native modal
// pump dispatches messages. ID correlation prevents late cancellation from
// closing a subsequent dialog. No RefCell borrow is held across COM calls.
pub fn cancel_active(id: Option<usize>) {
    ACTIVE.with(|a| {
        if let Some((active_id, ptr)) = a.get() {
            if id.is_none_or(|id| id == active_id) {
                let vtbl = unsafe { &**ptr.cast::<*const DialogVtbl>() };
                let result = unsafe { (vtbl.close)(ptr, CANCELLED) };
                if result < 0 { tracing::warn!(hresult = result, "cancel native picker failed"); }
            }
        }
    });
}

fn prepare(kind: Kind) -> Result<Com> {
    let mut ptr = null_mut();
    hr(unsafe { CoCreateInstance(&FileOpenDialog, null_mut(), CLSCTX_INPROC_SERVER,
        &IID_FILE_DIALOG, &mut ptr) }, "create native file dialog")?;
    ensure!(!ptr.is_null(), "native dialog returned no interface");
    let dialog = Com(ptr);
    let vtbl = dialog.vtable::<DialogVtbl>();
    let folder = matches!(kind, Kind::Folder);
    let options = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT
        | if folder { FOS_PICKFOLDERS } else { FOS_FILEMUSTEXIST };
    let title = wide(if folder { "Process Monitor - select working directory" } else { "Process Monitor - select application" });
    let label = wide("Path:");
    let select = wide("Select");
    unsafe {
        hr((vtbl.set_options)(ptr, options), "set native dialog options")?;
        if !folder {
            let name = wide("Applications (*.exe; *.bat; *.cmd)");
            let spec = wide("*.exe;*.bat;*.cmd");
            let filters = [Filter { name: name.as_ptr(), spec: spec.as_ptr() }];
            hr((vtbl.set_types)(ptr, 1, filters.as_ptr()), "set application file filter")?;
        }
        hr((vtbl.set_title)(ptr, title.as_ptr()), "set native dialog title")?;
        hr((vtbl.set_ok_label)(ptr, select.as_ptr()), "set native dialog select button")?;
        hr((vtbl.set_filename_label)(ptr, label.as_ptr()), "set native dialog path label")?;
    }
    Ok(dialog)
}

/// Preparation can dispatch reentrant COM messages before Show begins.
/// Cancellation is checked both before and after preparation, so a request
/// whose cancellation was already consumed cannot open a new modal window.
fn prepare_current<T>(cancelled: &impl Fn() -> bool, prepare: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    if cancelled() { return Ok(None); }
    let prepared = prepare()?;
    if cancelled() { return Ok(None); }
    Ok(Some(prepared))
}

fn show(hwnd: HWND, id: usize, kind: Kind, cancelled: impl Fn() -> bool) -> Result<Option<String>> {
    let Some(dialog) = prepare_current(&cancelled, || prepare(kind))? else { return Ok(None); };
    let ptr = dialog.0;
    let vtbl = dialog.vtable::<DialogVtbl>();
    let folder = matches!(kind, Kind::Folder);
    ACTIVE.with(|a| a.set(Some((id, ptr))));
    let active = Active;
    let result = unsafe { (vtbl.show)(ptr, hwnd) };
    drop(active);
    if result == CANCELLED || cancelled() { return Ok(None); }
    hr(result, "show native file dialog")?;
    let mut item = null_mut();
    hr(unsafe { (vtbl.get_result)(ptr, &mut item) }, "read native selection")?;
    ensure!(!item.is_null(), "native selection returned no item");
    let item = Com(item);
    let mut value = null_mut();
    hr(unsafe { (item.vtable::<ItemVtbl>().get_name)(item.0, SIGDN_FILESYSPATH, &mut value) }, "read selected filesystem path")?;
    ensure!(!value.is_null(), "native selection returned no path");
    let path = unsafe {
        let mut len = 0;
        while *value.add(len) != 0 { len += 1; }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(value, len)));
        CoTaskMemFree(value.cast());
        path
    };
    ensure!(path.is_absolute(), "selected path is not absolute");
    if folder { ensure!(path.is_dir(), "selected folder is no longer available"); }
    else {
        ensure!(path.is_file(), "selected application is no longer available");
        ensure!(path.extension().is_some_and(|ext|
            ["exe", "bat", "cmd"].iter().any(|allowed| ext.eq_ignore_ascii_case(allowed))),
            "select an EXE, BAT or CMD application");
    }
    Ok(Some(path.to_str().context("selected path is not valid Unicode")?.to_owned()))
}

impl Request {
    fn is_cancelled(&self, stop: &tokio::sync::watch::Sender<bool>) -> bool {
        self.cancelled.load(Ordering::Acquire) || self.reply.is_closed() || *stop.borrow()
    }
}

pub fn handle(hwnd: HWND, request: Request, stop: &tokio::sync::watch::Sender<bool>) {
    let result = show(hwnd, request.id, request.kind, || request.is_cancelled(stop));
    let _ = request.reply.send(result);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn failed_notification_releases_native_admission() {
        let (client, inbox) = channel(0);
        assert!(matches!(client.pick(Kind::File).await, Err(Error::Unavailable)));
        assert!(inbox.take().is_none());
        assert!(client.reserve_native().is_ok());
    }

    #[tokio::test]
    async fn preparation_observes_cancellation_before_dialog_registration() {
        let permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let (reply, result) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let request = Request { id: 1, kind: Kind::File, reply, cancelled: cancelled.clone(), _permit: permit };
        let (stop, _) = tokio::sync::watch::channel(false);
        assert!(!request.is_cancelled(&stop));
        // The cancellation precedes the receiver's destruction, exactly as
        // Cancellation::drop publishes before its native wake.
        let prepared = prepare_current(&|| request.is_cancelled(&stop), || {
            // Deterministically simulate a cancellation arriving while
            // preparation has control, before native Show is invoked.
            cancelled.store(true, Ordering::Release);
            Ok(())
        }).unwrap();
        assert!(prepared.is_none());
        assert!(request.is_cancelled(&stop));
        cancelled.store(false, Ordering::Release);
        stop.send_replace(true);
        assert!(request.is_cancelled(&stop));
        stop.send_replace(false);
        drop(result);
        assert!(request.is_cancelled(&stop));
    }
}
