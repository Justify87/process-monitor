//! Transient native picker role and bounded result channel. No COM in the supervisor.
use anyhow::{Context, Result, ensure};
use std::{ffi::{c_void, OsString}, fs::File, io::{Read, Write},
    os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::PathBuf, ptr::{null, null_mut}, sync::Arc};
use tokio::sync::{Semaphore, OwnedSemaphorePermit, Mutex};
use windows_sys::{core::GUID, Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HWND, SetHandleInformation, WAIT_OBJECT_0},
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
    System::{Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        Console::{GetStdHandle, STD_OUTPUT_HANDLE},
        Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject}},
    UI::Shell::{FileOpenDialog, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST,
        FOS_FILEMUSTEXIST, FOS_PICKFOLDERS, FOS_DONTADDTORECENT, SIGDN_FILESYSPATH},
}};

const CANCELLED: i32 = 0x800704C7u32 as i32;
const IID_FILE_DIALOG: GUID = GUID::from_u128(0x42f85136_db7e_439c_85f1_e4075d135fc8);
// A 32767-unit Windows path can occupy up to 98301 UTF-8 bytes.
const MAX_PAYLOAD: usize = 128 * 1024;

#[derive(Clone, Copy)]
pub enum Kind { File, Folder, Runtime }
impl Kind {
    pub fn parse(value: &str) -> Option<Self> {
        match value { "file" => Some(Self::File), "folder" => Some(Self::Folder), "runtime" => Some(Self::Runtime), _ => None }
    }
    fn argument(self) -> &'static str { match self { Self::File => "file", Self::Folder => "folder", Self::Runtime => "runtime" } }
}
pub enum Error { Busy, Unavailable, HostLost(u32), Native(anyhow::Error) }

struct Event(OwnedHandle);
impl Event {
    fn new() -> Result<Self> {
        let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
        ensure!(!handle.is_null(), "create picker cancellation event: {}", std::io::Error::last_os_error());
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }
    fn raw(&self) -> HANDLE { self.0.as_raw_handle() }
    fn signal(&self) -> Result<()> {
        ensure!(unsafe { SetEvent(self.raw()) } != 0, "signal picker cancellation: {}", std::io::Error::last_os_error());
        Ok(())
    }
}
struct CancelOnDrop(Arc<Event>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Err(error) = self.0.signal() {
            tracing::error!(%error, "could not signal picker request cancellation");
        }
    }
}

/// Admission is shared with the existing protected service operation.
/// Only a picker worker holds the separate lifecycle guard; shutdown never
/// waits for service consent. A cleanup failure is sticky until process exit.
#[derive(Clone)]
pub struct Client {
    one: Arc<Semaphore>,
    lifecycle: Arc<Mutex<Option<String>>>,
    shutdown: Arc<Event>,
}
impl Client {
    pub fn new() -> Result<Self> {
        Ok(Self { one: Arc::new(Semaphore::new(1)),
            lifecycle: Arc::new(Mutex::new(None)), shutdown: Arc::new(Event::new()?) })
    }
    pub fn reserve_native(&self) -> std::result::Result<OwnedSemaphorePermit, Error> {
        if unsafe { WaitForSingleObject(self.shutdown.raw(), 0) } != 258 { return Err(Error::Unavailable); }
        self.one.clone().try_acquire_owned().map_err(|_| Error::Busy)
    }
    pub async fn pick(&self, kind: Kind) -> std::result::Result<Option<String>, Error> {
        let permit = self.reserve_native()?;
        let mut lifecycle = self.lifecycle.clone().try_lock_owned().map_err(|_| Error::Busy)?;
        if lifecycle.is_some() { return Err(Error::Unavailable); }
        let cancel = Arc::new(Event::new().map_err(Error::Native)?);
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let shutdown = self.shutdown.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            // A worker panic must not be mistaken for verified cleanup.
            *lifecycle = Some("native picker lifecycle not verified".into());
            let (result, cleanup) = run_host(kind, &cancel, &shutdown);
            if let Err(error) = cleanup {
                tracing::error!(%error, "native picker cleanup failed");
                *lifecycle = Some(format!("{error:#}"));
                return Err(Error::Native(error));
            }
            *lifecycle = None;
            result
        }).await;
        result.map_err(|error| Error::Native(error.into()))?
    }
    pub async fn shutdown(&self) -> Result<()> {
        self.shutdown.signal()?;
        let lifecycle = self.lifecycle.lock().await;
        if let Some(error) = lifecycle.as_ref() { anyhow::bail!("native picker cleanup failed: {error}"); }
        Ok(())
    }
}

type Outcome = std::result::Result<Option<String>, Error>;
fn run_host(kind: Kind, cancel: &Event, shutdown: &Event) -> (Outcome, Result<()>) {
    // Cancellation before launch (including a queued blocking task) cannot
    // create a dialog. Cancellation concurrent with creation is handled by
    // the same wait immediately after atomic job assignment.
    for event in [cancel, shutdown] {
        if unsafe { WaitForSingleObject(event.raw(), 0) } != 258 {
            return (Err(Error::Unavailable), Ok(()));
        }
    }
    let (mut job, pipe) = match crate::job::PickerJob::launch(kind.argument()) {
        Ok(value) => value, Err(error) => return (Err(Error::Native(error)), Ok(())),
    };
    tracing::info!(pid = job.pid, "native picker host created in private job");
    // Drain while the child runs, not after waiting for its exit. The buffer
    // is bounded independently of the pipe's implementation-defined size.
    let reader = match std::thread::Builder::new().name("picker-result".into()).spawn(move || {
        let mut bytes = Vec::new();
        // Windows anonymous pipe closure can be reported as broken/disconnected
        // rather than Ok(0). The complete frame is validated after host exit.
        match pipe.take((MAX_PAYLOAD + 6) as u64).read_to_end(&mut bytes) {
            Ok(_) => Ok(bytes),
            Err(error) if matches!(error.raw_os_error(), Some(109 | 232 | 233)) => Ok(bytes),
            Err(error) => Err(error),
        }
    }) {
        Ok(reader) => reader,
        Err(error) => {
            let cleanup = job.terminate();
            return (Err(Error::Native(error.into())), cleanup);
        }
    };
    let result = (|| -> std::result::Result<u32, Error> {
        // Already assigned atomically, but no COM or Rust startup executed.
        // A cancellation during creation stops it without opening a window.
        for event in [cancel, shutdown] {
            if unsafe { WaitForSingleObject(event.raw(), 0) } != 258 { return Err(Error::Unavailable); }
        }
        job.start().map_err(Error::Native)?;
        tracing::info!(pid = job.pid, "native picker host started");
        let handles = [cancel.raw(), shutdown.raw(), job.process()];
        match unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, u32::MAX) } {
            wait if wait == WAIT_OBJECT_0 + 2 => job.exit_code().map_err(Error::Native),
            wait if wait == WAIT_OBJECT_0 || wait == WAIT_OBJECT_0 + 1 => Err(Error::Unavailable),
            _ => Err(Error::Native(std::io::Error::last_os_error().into())),
        }
    })();
    let cleanup = if result.is_err() { job.terminate() } else { Ok(()) };
    // Closing the dedicated job also terminates any remaining descendants.
    // The host clears inheritance of its result pipe before initializing COM.
    drop(job);
    // A malformed or leaked endpoint must not block supervisor completion.
    // On the normal path the closed writer wakes the reader immediately.
    if unsafe { WaitForSingleObject(reader.as_raw_handle(), 1000) } != WAIT_OBJECT_0 {
        // Exceptional I/O cancellation only. A failure is sticky: do not
        // admit another picker or report successful supervisor shutdown.
        unsafe { windows_sys::Win32::System::IO::CancelSynchronousIo(reader.as_raw_handle()); }
        if unsafe { WaitForSingleObject(reader.as_raw_handle(), 1000) } != WAIT_OBJECT_0 {
            return (Err(Error::Unavailable), Err(anyhow::anyhow!("picker result reader did not terminate")));
        }
        let _ = reader.join();
        return (Err(Error::Unavailable), Err(anyhow::anyhow!("picker result reader required forced cancellation")));
    }
    if cleanup.is_err() { let _ = reader.join(); return (Err(Error::Unavailable), cleanup); }
    let bytes = reader.join().map_err(|_| anyhow::anyhow!("picker result reader panicked"))
        .and_then(|r| r.context("read picker result"));
    tracing::info!("native picker host exited and result reader completed");
    let outcome = result.and_then(|code| {
        if code != 0 { return Err(Error::HostLost(code)); }
        decode(&bytes.map_err(Error::Native)?).map_err(Error::Native)
    });
    (outcome, Ok(()))
}

// One terminal frame (tag + little-endian u32 payload length + UTF-8) followed by EOF.
// Status 0 = user cancel, 1 = selected
// Unicode path, 2 = native error. A nonzero process exit is host loss, not
// user cancellation. Shutdown never trusts a partially delivered frame.
fn encode(result: Result<Option<String>>) -> Vec<u8> {
    let (tag, payload) = match result {
        Ok(None) => (0, String::new()),
        Ok(Some(path)) => (1, path),
        Err(error) => (2, format!("{error:#}")),
    };
    let (tag, payload) = if payload.len() > MAX_PAYLOAD {
        (2, "picker result exceeds limit".to_owned())
    } else { (tag, payload) };
    let mut bytes = vec![tag];
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(payload.as_bytes());
    bytes
}
fn decode(bytes: &[u8]) -> Result<Option<String>> {
    ensure!((5..=MAX_PAYLOAD + 5).contains(&bytes.len()), "invalid picker result size");
    let length = u32::from_le_bytes(bytes[1..5].try_into()?) as usize;
    ensure!(length == bytes.len() - 5, "incomplete or trailing picker result");
    let value = std::str::from_utf8(&bytes[5..]).context("invalid picker result Unicode")?;
    match bytes[0] {
        0 if value.is_empty() => Ok(None),
        1 if !value.contains('\0') && PathBuf::from(value).is_absolute() => Ok(Some(value.to_owned())),
        2 if !value.is_empty() => anyhow::bail!("native picker: {value}"),
        _ => anyhow::bail!("invalid picker result"),
    }
}

/// Internal role. Only the inherited stdout pipe is used; no config, token,
/// diagnostics initialization or runtime. The process uses the caller's user
/// identity (lifecycle isolation, not a privilege sandbox).
pub fn host(kind: Kind) -> Result<()> {
    let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    ensure!(!output.is_null() && output as isize != -1 &&
        unsafe { GetFileType(output) } == FILE_TYPE_PIPE, "native picker requires a result pipe");
    ensure!(unsafe { SetHandleInformation(output, HANDLE_FLAG_INHERIT, 0) } != 0,
        "protect picker result handle: {}", std::io::Error::last_os_error());
    let mut output = unsafe { File::from_raw_handle(output) };
    let result = (|| {
        let _apartment = crate::desktop::Apartment::new()?;
        show(kind)
    })();
    output.write_all(&encode(result)).context("write native picker result")?;
    Ok(())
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
    let title = wide(match kind { Kind::Folder => "Process Monitor - select working directory", Kind::File => "Process Monitor - select application", Kind::Runtime => "Process Monitor - select interpreter" });
    let label = wide("Path:");
    let select = wide("Select");
    unsafe {
        hr((vtbl.set_options)(ptr, options), "set native dialog options")?;
        if !folder {
            let (name, spec) = if matches!(kind, Kind::Runtime) {
                ("Interpreter (*.exe)", "*.exe")
            } else { ("Applications (*.exe; *.bat; *.cmd; *.ps1; *.py)", "*.exe;*.bat;*.cmd;*.ps1;*.py") };
            let name = wide(name);
            let spec = wide(spec);
            let filters = [Filter { name: name.as_ptr(), spec: spec.as_ptr() }];
            hr((vtbl.set_types)(ptr, 1, filters.as_ptr()), "set application file filter")?;
        }
        hr((vtbl.set_title)(ptr, title.as_ptr()), "set native dialog title")?;
        hr((vtbl.set_ok_label)(ptr, select.as_ptr()), "set native dialog select button")?;
        hr((vtbl.set_filename_label)(ptr, label.as_ptr()), "set native dialog path label")?;
    }
    Ok(dialog)
}

fn show(kind: Kind) -> Result<Option<String>> {
    let dialog = prepare(kind)?;
    let ptr = dialog.0;
    let vtbl = dialog.vtable::<DialogVtbl>();
    let folder = matches!(kind, Kind::Folder);
    let result = unsafe { (vtbl.show)(ptr, null_mut()) };
    if result == CANCELLED { return Ok(None); }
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
        let kind_found = crate::launch::TargetKind::classify(&path);
        ensure!(if matches!(kind, Kind::Runtime) { kind_found == Some(crate::launch::TargetKind::Exe) } else { kind_found.is_some() },
            "select a supported application or interpreter executable");
    }
    Ok(Some(path.to_str().context("selected path is not valid Unicode")?.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_unicode_result_and_distinct_cancel_error() {
        let path = "C:\\選択\\🦊.exe".to_owned();
        assert_eq!(decode(&encode(Ok(Some(path.clone())))).unwrap(), Some(path));
        assert_eq!(decode(&encode(Ok(None))).unwrap(), None);
        assert!(decode(&encode(Err(anyhow::anyhow!("COM failed")))).is_err());
        let mut truncated = encode(Ok(Some("C:\\file.exe".into())));
        truncated.pop();
        let mut trailing = encode(Ok(None));
        trailing.push(0);
        for malformed in [vec![], vec![0, 1], vec![1, 1, 0, 0, 0, 0xff], vec![9, 0, 0, 0, 0],
            vec![1; MAX_PAYLOAD + 6], truncated, trailing] {
            assert!(decode(&malformed).is_err());
        }
        assert!(decode(&encode(Ok(Some("relative.exe".into())))).is_err());
        assert!(decode(&encode(Ok(Some("x".repeat(MAX_PAYLOAD + 1))))).is_err());
    }
    #[test]
    fn cancellation_before_launch_is_not_a_user_selection() {
        let cancel = Event::new().unwrap();
        let shutdown = Event::new().unwrap();
        cancel.signal().unwrap();
        let (outcome, cleanup) = run_host(Kind::File, &cancel, &shutdown);
        assert!(matches!(outcome, Err(Error::Unavailable)));
        assert!(cleanup.is_ok());
    }
    #[tokio::test]
    async fn admission_and_shutdown_are_distinct_from_user_cancel() {
        let client = Client::new().unwrap();
        let permit = client.reserve_native().unwrap_or_else(|_| panic!("native admission"));
        assert!(matches!(client.pick(Kind::File).await, Err(Error::Busy)));
        client.shutdown().await.unwrap();
        drop(permit);
        assert!(matches!(client.pick(Kind::Folder).await, Err(Error::Unavailable)));
    }
}
