//! Explicit, local, read-only process observation. Native MI (WMIDCOM)
//! supplies Win32_Process properties; live OS handles establish account,
//! session, image and creation identity independently. No raw command lines
//! leave this module; learning returns parsed arguments only for processes
//! verified in the caller's own job. No permanent scanner, no process control.
use crate::{manager::Reservations, config::ProcessConfig, identity::{Claim, FileIdentity}, launch::{ResolvedLaunch, TargetKind}};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{ffi::c_void, mem::{size_of, transmute}, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Component, Path, PathBuf, Prefix}, ptr::{null, null_mut},
    sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc}, thread, time::{Duration, SystemTime, UNIX_EPOCH}};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, HMODULE, FreeLibrary, LocalFree, SYSTEMTIME, WAIT_TIMEOUT},
    Globalization::{CompareStringOrdinal, CSTR_EQUAL},
    Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenSessionId, TokenUser},
    System::{LibraryLoader::{LoadLibraryExW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32},
        Threading::{GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
        QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
        Time::SystemTimeToFileTime, Wmi::*},
    UI::Shell::CommandLineToArgvW,
};

// SDK MI_CALL is WINAPI. windows-sys 0.61.2 deliberately exposes the
// inline API's function table slots as isize. Use the exact mi.h signature
// at each call (SDK 527806d20d83, windows-rs release d468916ac27a).
macro_rules! mi_fn {
    ($slot:expr, $signature:ty) => {{
        let slot = $slot;
        assert_ne!(slot, 0, "missing native MI function");
        transmute::<isize, $signature>(slot)
    }};
}
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
fn mi_ok(result: MI_Result, operation: &str) -> Result<()> {
    ensure!(result == MI_RESULT_OK, "native MI {operation} failed ({result})");
    Ok(())
}
// Load only the OS copy, on demand. A missing MI component must not
// prevent the supervisor, tray or other applications from starting.
struct Library(HMODULE);
impl Library {
    fn open() -> Result<Self> {
        let path = crate::launch::system_directory()
            .map_err(|_| anyhow::anyhow!("Windows system directory unavailable"))?.join("mi.dll");
        let path = wide(path.to_str().context("Windows system directory unavailable")?);
        let module = unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        ensure!(!module.is_null(), "Windows Management Infrastructure is unavailable");
        Ok(Self(module))
    }
    fn initialize(&self, application: &mut MI_Application) -> Result<()> {
        let symbol = unsafe { GetProcAddress(self.0, c"MI_Application_InitializeV1".as_ptr().cast()) }
            .context("Windows Management Infrastructure entrypoint unavailable")?;
        // The SDK export uses the C ABI, unlike the MI_CALL function tables.
        let initialize = unsafe { transmute::<unsafe extern "system" fn() -> isize,
            unsafe extern "C" fn(u32, *const u16, *mut *mut MI_Instance, *mut MI_Application) -> MI_Result>(symbol) };
        mi_ok(unsafe { initialize(0, null(), null_mut(), application) }, "initialize")
    }
}
impl Drop for Library {
    fn drop(&mut self) { unsafe { FreeLibrary(self.0); } }
}
struct Application(MI_Application);
impl Drop for Application {
    fn drop(&mut self) {
        if !self.0.ft.is_null() {
            unsafe { let _ = mi_fn!((*self.0.ft).Close, unsafe extern "system" fn(*mut MI_Application) -> MI_Result)(&mut self.0); }
        }
    }
}
struct Session(MI_Session);
impl Drop for Session {
    fn drop(&mut self) {
        if !self.0.ft.is_null() {
            unsafe { let _ = mi_fn!((*self.0.ft).Close, unsafe extern "system" fn(*mut MI_Session, *mut c_void,
                Option<unsafe extern "system" fn(*mut c_void)>) -> MI_Result)(&mut self.0, null_mut(), None); }
        }
    }
}
struct Options(MI_OperationOptions);
impl Drop for Options {
    fn drop(&mut self) {
        if !self.0.ft.is_null() {
            unsafe { mi_fn!((*self.0.ft).Delete, unsafe extern "system" fn(*mut MI_OperationOptions))(&mut self.0); }
        }
    }
}
struct Operation { handle: MI_Operation, finished: bool }
impl Operation {
    // The returned instance belongs to MI and is valid only until the next
    // pull or close. Copy its bounded fields before calling this again.
    fn next(&mut self) -> Result<*const MI_Instance> {
        ensure!(!self.handle.ft.is_null(), "native MI did not initialize operation");
        let mut instance = null();
        let mut more = 0u8;
        let mut result = MI_RESULT_OK;
        let mut message = null();
        let mut details = null();
        let call = unsafe { mi_fn!((*self.handle.ft).GetInstance, unsafe extern "system" fn(
            *mut MI_Operation, *mut *const MI_Instance, *mut u8, *mut MI_Result,
            *mut *const u16, *mut *const MI_Instance) -> MI_Result)(
            &mut self.handle, &mut instance, &mut more, &mut result, &mut message, &mut details) };
        if call == MI_RESULT_OK { self.finished = more == 0; }
        mi_ok(call, "pull")?;
        mi_ok(result, "query")?;
        Ok(instance)
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        if self.handle.ft.is_null() { return; }
        unsafe {
            if !self.finished {
                let _ = mi_fn!((*self.handle.ft).Cancel, unsafe extern "system" fn(*mut MI_Operation,
                    MI_CancellationReason) -> MI_Result)(&mut self.handle, MI_REASON_NONE);
                // Microsoft's sync API requires consuming the final result
                // even after Cancel, otherwise Close may block. All cleanup
                // stays on the bounded worker, never the caller or manager.
                while !self.finished {
                    if self.next().is_err() && !self.finished { break; }
                }
            }
            let _ = mi_fn!((*self.handle.ft).Close, unsafe extern "system" fn(*mut MI_Operation) -> MI_Result)(&mut self.handle);
        }
    }
}

// MI is initialized once per application (Microsoft's contract for
// MI_Application_InitializeV1). Native evidence (dev runs 49825994121 and
// 49826901981): initialize/query/close per scan retained two OS handles each
// time; one application with a new session per query stays constant.
// Loaded lazily on the first explicit request; closed after supervisor
// shutdown once the last in-flight scan returns its reference.
struct Provider {
    // Declaration order: close the application before unloading the module.
    application: Application,
    _library: Library,
}
// The MI application handle is used only through MI's own thread-safe API.
unsafe impl Send for Provider {}
unsafe impl Sync for Provider {}
static PROVIDER: std::sync::Mutex<Option<Arc<Provider>>> = std::sync::Mutex::new(None);
static RELEASED: AtomicBool = AtomicBool::new(false);
fn provider() -> Result<Arc<Provider>> {
    let mut slot = PROVIDER.lock().map_err(|_| anyhow::anyhow!("native MI provider unavailable"))?;
    ensure!(!RELEASED.load(Ordering::Acquire), "native discovery unavailable during shutdown");
    if let Some(provider) = slot.as_ref() { return Ok(provider.clone()); }
    let library = Library::open()?;
    let mut application = Application(MI_Application::default());
    library.initialize(&mut application.0)?;
    ensure!(!application.0.ft.is_null(), "native MI missing application table");
    let provider = Arc::new(Provider { application, _library: library });
    *slot = Some(provider.clone());
    Ok(provider)
}
/// After supervisor shutdown: no new scans; close MI with the last reference.
pub(crate) fn release() {
    RELEASED.store(true, Ordering::Release);
    let provider = PROVIDER.lock().ok().and_then(|mut slot| slot.take());
    drop(provider);
}

fn query(session_id: u32, cancelled: &AtomicBool) -> Result<Vec<Row>> {
    // Reverse declaration order closes operation/options/session before the
    // shared application reference is released.
    let provider = provider()?;
    let application = &provider.application.0 as *const MI_Application as *mut MI_Application;
    let mut session = Session(MI_Session::default());
    // NULL destination + NULL protocol is the documented local WMIDCOM path.
    mi_ok(unsafe { mi_fn!((*(*application).ft).NewSession, unsafe extern "system" fn(
        *mut MI_Application, *const u16, *const u16, *mut MI_DestinationOptions,
        *mut MI_SessionCallbacks, *mut *mut MI_Instance, *mut MI_Session) -> MI_Result)(
        application, null(), null(), null_mut(), null_mut(), null_mut(), &mut session.0) }, "local session")?;
    ensure!(!session.0.ft.is_null(), "native MI missing session table");
    let mut options = Options(MI_OperationOptions::default());
    mi_ok(unsafe { mi_fn!((*(*application).ft).NewOperationOptions, unsafe extern "system" fn(
        *mut MI_Application, u8, *mut MI_OperationOptions) -> MI_Result)(
        application, 0, &mut options.0) }, "operation options")?;
    ensure!(!options.0.ft.is_null(), "native MI missing options table");
    let timeout = MI_Interval { seconds: 2, ..Default::default() };
    let option = wide("__MI_OPERATIONOPTIONS_TIMEOUT");
    mi_ok(unsafe { mi_fn!((*options.0.ft).SetInterval, unsafe extern "system" fn(
        *mut MI_OperationOptions, *const u16, *const MI_Interval, u32) -> MI_Result)(
        &mut options.0, option.as_ptr(), &timeout, 0) }, "operation timeout")?;
    let namespace = wide("root/cimv2");
    let dialect = wide("WQL");
    // Interpolate only a native integer, never user-supplied query syntax.
    let expression = wide(&format!("SELECT ProcessId,Name,SessionId,CreationDate,ExecutablePath,CommandLine FROM Win32_Process WHERE SessionId={session_id}"));
    let mut operation = Operation { handle: MI_Operation::default(), finished: false };
    unsafe { mi_fn!((*session.0.ft).QueryInstances, unsafe extern "system" fn(
        *mut MI_Session, u32, *mut MI_OperationOptions, *const u16, *const u16, *const u16,
        *mut MI_OperationCallbacks, *mut MI_Operation))(
        &mut session.0, MI_OPERATIONFLAGS_STANDARD_RTTI, &mut options.0, namespace.as_ptr(),
        dialect.as_ptr(), expression.as_ptr(), null_mut(), &mut operation.handle); }
    let mut rows = Vec::new();
    let mut text_bytes = 0usize;
    while !operation.finished {
        ensure!(!cancelled.load(Ordering::Acquire), "native observation cancelled");
        let instance = operation.next()?;
        if !instance.is_null() {
            ensure!(rows.len() < 2048, "native MI process inventory exceeds observation bound");
            let row = Row::copy(instance)?;
            text_bytes += row.name.len() + row.command.as_ref().map_or(0, String::len)
                + row.image.as_ref().map_or(0, |p| p.as_os_str().len());
            ensure!(text_bytes <= 2 * 1024 * 1024, "native MI text inventory exceeds observation bound");
            rows.push(row);
        }
    }
    Ok(rows)
}

fn property(instance: *const MI_Instance, name: &str, expected: MI_Type) -> Option<MI_Value> {
    let name = wide(name);
    let mut value = MI_Value::default();
    let mut kind = 0;
    let mut flags = 0;
    let result = unsafe {
        if (*instance).ft.is_null() { return None; }
        mi_fn!((*(*instance).ft).GetElement, unsafe extern "system" fn(
            *const MI_Instance, *const u16, *mut MI_Value, *mut MI_Type, *mut u32, *mut u32) -> MI_Result)(
            instance, name.as_ptr(), &mut value, &mut kind, &mut flags, null_mut())
    };
    (result == MI_RESULT_OK && kind == expected && flags & MI_FLAG_NULL == 0).then_some(value)
}
fn number(instance: *const MI_Instance, name: &str) -> Option<u32> {
    property(instance, name, MI_UINT32).map(|v| unsafe { v.uint32 })
}
fn string(instance: *const MI_Instance, name: &str) -> Option<String> {
    let ptr = unsafe { property(instance, name, MI_STRING)?.string };
    if ptr.is_null() { return None; }
    // MI provides a null-terminated string valid for this result. Never
    // retain pointers or unbounded strings across GetInstance calls.
    for n in 0..32768 {
        if unsafe { *ptr.add(n) } == 0 {
            return String::from_utf16(unsafe { std::slice::from_raw_parts(ptr, n) }).ok();
        }
    }
    None
}
fn ticks(time: FILETIME) -> u64 { (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime) }
fn timestamp(value: MI_Datetime) -> Option<u64> {
    if value.isTimestamp == 0 { return None; }
    let stamp = unsafe { value.u.timestamp };
    if stamp.microseconds >= 1_000_000 || stamp.utc.unsigned_abs() > 24 * 60 { return None; }
    let time = SYSTEMTIME { wYear: stamp.year.try_into().ok()?, wMonth: stamp.month.try_into().ok()?,
        wDay: stamp.day.try_into().ok()?, wHour: stamp.hour.try_into().ok()?,
        wMinute: stamp.minute.try_into().ok()?, wSecond: stamp.second.try_into().ok()?,
        ..Default::default() };
    let mut filetime = FILETIME::default();
    if unsafe { SystemTimeToFileTime(&time, &mut filetime) } == 0 { return None; }
    let utc = i128::from(ticks(filetime)) + i128::from(stamp.microseconds) * 10
        - i128::from(stamp.utc) * 60 * 10_000_000;
    utc.try_into().ok()
}
struct Row {
    pid: u32,
    name: String,
    session: u32,
    created: Option<u64>,
    image: Option<PathBuf>,
    command: Option<String>,
}
impl Row {
    fn copy(instance: *const MI_Instance) -> Result<Self> {
        Ok(Self {
            pid: number(instance, "ProcessId").context("MI row missing PID")?,
            name: string(instance, "Name").context("MI row missing process name")?,
            session: number(instance, "SessionId").context("MI row missing session")?,
            created: property(instance, "CreationDate", MI_DATETIME).and_then(|v| timestamp(unsafe { v.datetime })),
            image: string(instance, "ExecutablePath").filter(|s| !s.is_empty()).map(PathBuf::from),
            command: string(instance, "CommandLine").filter(|s| !s.is_empty()),
        })
    }
}

fn handle(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() || raw as isize == -1 { return Err(std::io::Error::last_os_error().into()); }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
#[derive(PartialEq, Eq)]
struct Scope { user: String, session: u32 }
impl Scope {
    fn process(process: HANDLE) -> Result<Self> {
        let mut token = null_mut();
        ensure!(unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } != 0, "process token unavailable");
        let token = handle(token)?;
        let mut size = 0;
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size); }
        ensure!(size as usize >= size_of::<TOKEN_USER>() && size <= 65536, "unsupported process token size");
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        ensure!(unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, buffer.as_mut_ptr().cast(), size, &mut size) } != 0,
            "process owner unavailable");
        let user = crate::service_security::sid_string(unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid })?;
        let mut session = 0u32;
        ensure!(unsafe { GetTokenInformation(token.as_raw_handle(), TokenSessionId, (&mut session as *mut u32).cast(),
            size_of::<u32>() as u32, &mut size) } != 0, "process session unavailable");
        Ok(Self { user, session })
    }
}
enum Live {
    Gone,
    Foreign,
    Unverified,
    Verified { process: OwnedHandle, image: PathBuf },
}
fn live(row: &Row, scope: &Scope) -> Live {
    if row.session != scope.session { return Live::Foreign; }
    let process = match handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, row.pid) }) {
        Ok(process) => process,
        Err(e) if e.downcast_ref::<std::io::Error>().and_then(|e| e.raw_os_error()) == Some(87) => return Live::Gone,
        Err(_) => return Live::Unverified,
    };
    let raw = process.as_raw_handle();
    match unsafe { WaitForSingleObject(raw, 0) } {
        WAIT_TIMEOUT => {},
        0 => return Live::Gone,
        _ => return Live::Unverified,
    }
    match Scope::process(raw) {
        Ok(actual) if actual != *scope => return Live::Foreign,
        Ok(_) => {},
        Err(_) => return Live::Unverified,
    }
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetProcessTimes(raw, &mut creation, &mut exit, &mut kernel, &mut user) } == 0
        || !row.created.is_some_and(|observed| ticks(creation).abs_diff(observed) <= 9) {
        return Live::Unverified;
    }
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(raw, 0, buffer.as_mut_ptr(), &mut size) } == 0 { return Live::Unverified; }
    let Ok(image) = String::from_utf16(&buffer[..size as usize]) else { return Live::Unverified; };
    let image = PathBuf::from(image);
    // Compare the provider image with independently queried image, not just
    // the provider PID. Resolve aliases when their exact file is accessible.
    let image_verified = row.image.as_deref().is_some_and(|other|
        path_equal(&image, other) || same_file(&image, other));
    if !image_verified { return Live::Unverified; }
    Live::Verified { process, image }
}
fn local_path(path: &Path) -> bool {
    path.is_absolute() && matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}
fn ordinal_case_equal(a: &str, b: &str) -> bool {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    let (Ok(an), Ok(bn)) = (i32::try_from(a.len()), i32::try_from(b.len())) else { return false; };
    unsafe { CompareStringOrdinal(a.as_ptr(), an, b.as_ptr(), bn, 1) == CSTR_EQUAL }
}
fn path_equal(a: &Path, b: &Path) -> bool {
    a == b || a.to_str().zip(b.to_str()).is_some_and(|(a,b)| ordinal_case_equal(a,b))
}
fn same_file(a: &Path, b: &Path) -> bool {
    local_path(a) && local_path(b) && FileIdentity::open(a).ok().zip(FileIdentity::open(b).ok())
        .is_some_and(|(a,b)| a.matches(&b))
}
fn file_name_eq(path: &Path, name: &str) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|s| ordinal_case_equal(s,name))
}
fn args(command: &str) -> Option<Vec<String>> {
    let mut count = 0i32;
    let wide = wide(command);
    let argv = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
    if argv.is_null() { return None; }
    struct Arguments(*mut *mut u16);
    impl Drop for Arguments { fn drop(&mut self) { unsafe { LocalFree(self.0.cast()); } } }
    let _memory = Arguments(argv);
    if !(1..=16384).contains(&count) { return None; }
    let mut result = Vec::new();
    for ptr in unsafe { std::slice::from_raw_parts(argv, count as usize) } {
        let mut len = 0;
        while len < 32768 && unsafe { *ptr.add(len) } != 0 { len += 1; }
        if len == 32768 { return None; }
        result.push(String::from_utf16(unsafe { std::slice::from_raw_parts(*ptr, len) }).ok()?);
    }
    if result.first().is_none_or(String::is_empty) { return None; }
    Some(result)
}

enum Entrypoint<'a> { File(&'a str), Other, Unknown }
fn entrypoint(kind: TargetKind, argv: &[String]) -> Entrypoint<'_> {
    let mut iter = argv.iter().skip(1);
    while let Some(arg) = iter.next() {
        match kind {
            TargetKind::Python => {
                match arg.as_str() {
                    "-m" | "-c" | "-" => return Entrypoint::Other,
                    "--" => return iter.next().map_or(Entrypoint::Unknown, |s| Entrypoint::File(s)),
                    "-I" | "-E" | "-s" | "-S" | "-B" | "-u" | "-O" | "-OO" | "-q" | "-v" | "-b" | "-bb" | "-P" => {},
                    "-W" | "-X" => { if iter.next().is_none() { return Entrypoint::Unknown; } }
                    _ if arg.starts_with("-W") || arg.starts_with("-X") => {},
                    _ if arg.starts_with('-') => return Entrypoint::Unknown,
                    _ => return Entrypoint::File(arg),
                }
            }
            TargetKind::PowerShell => {
                match arg.to_ascii_lowercase().as_str() {
                    "-file" | "/file" | "-f" => return iter.next().map_or(Entrypoint::Unknown, |s| Entrypoint::File(s)),
                    "-noprofile" | "-noninteractive" | "-nologo" | "-sta" | "-mta" => {},
                    "-executionpolicy" => { if iter.next().is_none() { return Entrypoint::Unknown; } }
                    "-command" | "-encodedcommand" | "-c" | "-enc" => return Entrypoint::Other,
                    _ if arg.starts_with('-') => return Entrypoint::Unknown,
                    _ => return Entrypoint::File(arg),
                }
            }
            _ => return Entrypoint::Unknown,
        }
    }
    Entrypoint::Other
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State { Clear, RunningElsewhere, RunningManaged, PossibleDuplicate, DiscoveryUnavailable, Unconfigured, Disabled }
#[derive(Clone, Serialize)]
pub(crate) struct Evidence {
    pub(crate) state: State,
    pub(crate) checked_at: u64,
    pub(crate) pids: Vec<u32>,
    // Fixed stage or numeric MI error, never a provider string or raw argv.
    pub(crate) reason: Option<String>,
}
impl Evidence {
    fn new(state: State, pids: Vec<u32>) -> Self {
        Self { state, pids, reason: None, checked_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() }
    }
    pub(crate) fn block_message(&self) -> Option<&'static str> {
        match self.state {
            State::RunningElsewhere => Some("Matching external application is running"),
            State::RunningManaged => Some("Matching application is running in another managed job"),
            State::PossibleDuplicate => Some("Possible duplicate application; process identity could not be verified"),
            State::DiscoveryUnavailable => Some("Application instance discovery unavailable"),
            State::Clear | State::Unconfigured | State::Disabled => None,
        }
    }
    fn unavailable(reason: &str) -> Self {
        let mut evidence = Self::new(State::DiscoveryUnavailable, vec![]);
        evidence.reason = Some(reason.to_owned());
        evidence
    }
}
#[derive(Clone, Copy)]
enum Match { None, Possible, Definite }
fn relevant(launch: &ResolvedLaunch, name: &str) -> bool {
    match launch.kind {
        TargetKind::Exe => file_name_eq(&launch.target, name),
        TargetKind::Batch => name.eq_ignore_ascii_case("cmd.exe"),
        TargetKind::PowerShell => ["powershell.exe","pwsh.exe"].iter().any(|n| name.eq_ignore_ascii_case(n)),
        TargetKind::Python => ["python.exe","python3.exe"].iter().any(|n| name.eq_ignore_ascii_case(n)),
    }
}
fn mentions_target(launch: &ResolvedLaunch, argv: &[String]) -> bool {
    argv.iter().skip(1).any(|s| {
        let path = Path::new(s);
        path_equal(path, &launch.target) || path.file_name().and_then(|n| n.to_str())
            .is_some_and(|name| file_name_eq(&launch.target, name))
    })
}
fn strongest(a: Match, b: Match) -> Match {
    match (a, b) {
        (Match::Definite, _) | (_, Match::Definite) => Match::Definite,
        (Match::Possible, _) | (_, Match::Possible) => Match::Possible,
        _ => Match::None,
    }
}
// User-confirmed child selector: verified image file plus ordered tokens.
fn child_matching(launch: &ResolvedLaunch, claim: &Claim, row: &Row, image_file: Option<&FileIdentity>) -> Match {
    let Some(selector) = claim.child() else { return Match::None; };
    let hint = launch.child.as_ref().is_some_and(|c| file_name_eq(&c.executable, &row.name));
    let Some(file) = image_file else { return if hint { Match::Possible } else { Match::None }; };
    if !selector.matches_file(file) { return Match::None; }
    match row.command.as_deref().and_then(args) {
        Some(argv) if selector.matches_args(argv.get(1..).unwrap_or_default()) => Match::Definite,
        Some(_) => Match::None,
        None => Match::Possible,
    }
}
fn matching(launch: &ResolvedLaunch, claim: &Claim, runtimes: &[FileIdentity], row: &Row,
    image_file: Option<&FileIdentity>) -> Match {
    let hint = relevant(launch, &row.name);
    if launch.kind == TargetKind::Exe {
        let Some(file) = image_file else { return if hint { Match::Possible } else { Match::None }; };
        if !claim.matches_file(file) { return Match::None; }
        return match row.command.as_deref().and_then(args) {
            Some(argv) if claim.matches_args(&argv[1..]) => Match::Definite,
            Some(_) => Match::None,
            None => Match::Possible,
        };
    }
    if !hint { return Match::None; }
    let known_runtime = image_file.is_some_and(|image| runtimes.iter().any(|r| r.matches(image)));
    let Some(command) = row.command.as_deref() else { return Match::Possible; };
    let Some(argv) = args(command) else { return Match::Possible; };
    if launch.kind == TargetKind::Batch {
        // Only the resolver's exact CMD grammar is proven, never a generic
        // shell parse. An apparent target in other CMD syntax is uncertain.
        if command.eq_ignore_ascii_case(&launch.command_line) && known_runtime { return Match::Definite; }
        return if mentions_target(launch, &argv) ||
            launch.target.file_name().and_then(|n| n.to_str()).is_some_and(|n|
                command.to_ascii_lowercase().contains(&n.to_ascii_lowercase())) { Match::Possible } else { Match::None };
    }
    match entrypoint(launch.kind, &argv) {
        Entrypoint::Other => Match::None,
        Entrypoint::Unknown => if mentions_target(launch, &argv) { Match::Possible } else { Match::None },
        Entrypoint::File(path) => {
            let path = Path::new(path);
            if !local_path(path) {
                return if path.file_name().and_then(|n| n.to_str()).is_some_and(|name| file_name_eq(&launch.target, name))
                    || path.is_absolute() && path_equal(path, &launch.target) { Match::Possible } else { Match::None };
            }
            match FileIdentity::open(path) {
                Ok(file) if claim.matches_file(&file) => if known_runtime { Match::Definite } else { Match::Possible },
                Ok(_) => Match::None,
                Err(_) if path.file_name().and_then(|n| n.to_str()).is_some_and(|name| file_name_eq(&launch.target, name)) => Match::Possible,
                Err(_) => Match::None,
            }
        }
    }
}

fn internal_role(argv: &[String]) -> bool {
    match argv.get(1..).unwrap_or_default() {
        [] => true,
        [role] => matches!(role.as_str(), "--login" | "--login-dashboard" | "--desktop-supervisor"),
        [role, option] => match role.as_str() {
            "--desktop-supervisor" => option == "--separate",
            "--native-picker" => crate::picker::Kind::parse(option).is_some(),
            "--service-admin" => crate::service::AdminAction::parse(option).is_some(),
            "run" | "service" => Path::new(option).is_absolute(),
            _ => false,
        },
        _ => false,
    }
}
fn inspect_inner(launch: &ResolvedLaunch, claim: &Claim, reservations: &Reservations, cancelled: &AtomicBool) -> Result<Evidence> {
    if launch.allow_multiple_instances { return Ok(Evidence::new(State::Disabled, vec![])); }
    let mut runtimes = Vec::new();
    if launch.kind != TargetKind::Exe {
        runtimes.push(FileIdentity::open(&launch.executable)
            .map_err(|_| anyhow::anyhow!("Interpreter file identity cannot be verified"))?);
        if matches!(launch.kind, TargetKind::PowerShell | TargetKind::Python) {
            for path in crate::launch::runtime_candidates(&launch.target)
                .map_err(|_| anyhow::anyhow!("Interpreter discovery unavailable"))? {
                if let Ok(runtime) = FileIdentity::open(&path) { runtimes.push(runtime); }
            }
        }
    }
    let scope = Scope::process(unsafe { GetCurrentProcess() })?;
    let self_image = std::env::current_exe().ok().and_then(|path| FileIdentity::open(&path).ok());
    let mut definite = Vec::new();
    let mut managed = Vec::new();
    let mut possible = Vec::new();
    for row in query(scope.session, cancelled)? {
        ensure!(!cancelled.load(Ordering::Acquire), "native observation cancelled");
        // The current supervisor itself cannot be an external instance.
        if row.pid == std::process::id() { continue; }
        // A child selector may name any executable (including aliases), so
        // its configuration disables the process-name prefilter.
        let child_hint = launch.child.as_ref().is_some_and(|c| file_name_eq(&c.executable, &row.name));
        if launch.kind != TargetKind::Exe && claim.child().is_none() && !relevant(launch, &row.name) { continue; }
        match live(&row, &scope) {
            Live::Gone | Live::Foreign => {},
            Live::Unverified => if relevant(launch, &row.name) || child_hint { possible.push(row.pid); },
            Live::Verified { process, image } => {
                let image_file = local_path(&image).then(|| FileIdentity::open(&image).ok()).flatten();
                let matched = strongest(matching(launch, claim, &runtimes, &row, image_file.as_ref()),
                    child_matching(launch, claim, &row, image_file.as_ref()));
                if matches!(matched, Match::None) { continue; }
                let owner = reservations.owner_of(&process);
                if owner.as_deref() == Some(launch.id.as_str()) { continue; }
                if self_image.as_ref().zip(image_file.as_ref()).is_some_and(|(own, file)| own.matches(file)) &&
                    row.command.as_deref().and_then(args).is_some_and(|argv| internal_role(&argv)) {
                    continue;
                }
                // Hold the original handle through matching and reject an
                // ended process even if its PID has already been reused.
                if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_TIMEOUT { continue; }
                match matched {
                    Match::None => {},
                    Match::Possible => possible.push(row.pid),
                    Match::Definite if owner.is_some() => managed.push(row.pid),
                    Match::Definite => definite.push(row.pid),
                }
            }
        }
    }
    let (state, mut pids) = if !definite.is_empty() { (State::RunningElsewhere, definite) }
        else if !managed.is_empty() { (State::RunningManaged, managed) }
        else if !possible.is_empty() { (State::PossibleDuplicate, possible) }
        else if launch.kind == TargetKind::Batch && claim.child().is_none() { (State::Unconfigured, Vec::new()) }
        else { (State::Clear, Vec::new()) };
    pids.sort_unstable(); pids.dedup(); pids.truncate(32);
    Ok(Evidence::new(state, pids))
}

// A hung native provider consumes a slot until it actually returns, not
// merely until the caller times out. At most two outstanding native scans
// per supervisor; no persistent worker, scheduler or implicit polling.
const MAX_SCANS: usize = 2;
const WAIT: Duration = Duration::from_secs(3);
// Launch admission queues for a slot instead of failing as unavailable when
// concurrent starts (at most 16 lifecycle workers) exceed the two scans.
// Each slot is released within its own provider deadline in normal operation.
const PERMIT_WAIT: Duration = Duration::from_secs(30);
static SCANS: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Permit {
    fn acquire() -> Option<Self> {
        SCANS.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_SCANS).then_some(n + 1)).ok().map(|_| Self)
    }
}
impl Drop for Permit { fn drop(&mut self) { SCANS.fetch_sub(1, Ordering::AcqRel); } }
fn bounded<T: Send + 'static>(work: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static) -> Result<T> {
    bounded_request(&AtomicBool::new(false), false, work)
}
fn bounded_request<T: Send + 'static>(request_cancel: &AtomicBool, wait_for_permit: bool,
    work: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static) -> Result<T> {
    let queued = std::time::Instant::now() + PERMIT_WAIT;
    let permit = loop {
        ensure!(!request_cancel.load(Ordering::Acquire), "Native discovery cancelled");
        if let Some(permit) = Permit::acquire() { break permit; }
        ensure!(wait_for_permit && std::time::Instant::now() < queued, "Native discovery is busy");
        thread::sleep(Duration::from_millis(10));
    };
    let deadline = std::time::Instant::now() + WAIT;
    let cancel = Arc::new(AtomicBool::new(false));
    let cancelled = cancel.clone();
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new().name("application-observation".into()).spawn(move || {
        let result = work(&cancelled);
        drop(permit);
        let _ = tx.send(result);
    }).context("Native discovery worker unavailable")?;
    loop {
        if request_cancel.load(Ordering::Acquire) {
            cancel.store(true, Ordering::Release);
            anyhow::bail!("Native discovery cancelled");
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(remaining.min(Duration::from_millis(20))) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) if remaining.is_zero() => {
                cancel.store(true, Ordering::Release);
                anyhow::bail!("Native discovery did not complete within its time limit");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {},
            Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("Native discovery worker ended without returning evidence"),
        }
    }
}
/// A live process verified in the application's own job, offered to the
/// user as a child identity suggestion. Never persisted automatically.
#[derive(Serialize)]
pub(crate) struct Candidate {
    pid: u32,
    executable: PathBuf,
    args: Vec<String>,
}
const MAX_CANDIDATES: usize = 32;
const MAX_TOKENS: usize = 64;
pub(crate) fn owned_candidates(membership: std::sync::Weak<crate::job::Membership>, root: u32) -> Result<Vec<Candidate>> {
    bounded(move |cancel| {
        let scope = Scope::process(unsafe { GetCurrentProcess() })?;
        let self_image = std::env::current_exe().ok().and_then(|path| FileIdentity::open(&path).ok());
        let mut found = Vec::new();
        for row in query(scope.session, cancel)? {
            ensure!(!cancel.load(Ordering::Acquire), "native observation cancelled");
            // The root is already covered by the automatic identity.
            if row.pid == root || row.pid == std::process::id() { continue; }
            let Live::Verified { process, image } = live(&row, &scope) else { continue; };
            let job = membership.upgrade().context("Application stopped while detecting child processes")?;
            if !job.contains(&process).unwrap_or(false) { continue; }
            if !local_path(&image) || !image.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { continue; }
            let Some(argv) = row.command.as_deref().and_then(args) else { continue; };
            if self_image.as_ref().is_some_and(|own| FileIdentity::open(&image).ok().is_some_and(|f| own.matches(&f)))
                && internal_role(&argv) { continue; }
            if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_TIMEOUT { continue; }
            // Any ordered subset of the actual tokens is a valid selector, so
            // bounding the suggestion never produces a non-matching profile.
            let args = argv.into_iter().skip(1).filter(|a| !a.is_empty() && a.len() <= 1024).take(MAX_TOKENS).collect();
            found.push(Candidate { pid: row.pid, executable: image, args });
            if found.len() >= MAX_CANDIDATES { break; }
        }
        Ok(found)
    })
}
pub(crate) fn inspect_resolved(launch: ResolvedLaunch, claim: Claim, reservations: Arc<Reservations>, cancel: &AtomicBool) -> Evidence {
    if launch.allow_multiple_instances { return Evidence::new(State::Disabled, vec![]); }
    match bounded_request(cancel, true, move |cancel| inspect_inner(&launch, &claim, &reservations, cancel)) {
        Ok(evidence) => evidence,
        Err(error) => Evidence::unavailable(&error.to_string()),
    }
}
pub(crate) fn inspect(config: ProcessConfig, service: bool, reservations: Arc<Reservations>) -> Evidence {
    match bounded(move |cancel| {
        let launch = crate::launch::resolve(&config, service)
            .map_err(|_| anyhow::anyhow!("Application configuration cannot be resolved"))?;
        if launch.allow_multiple_instances { return Ok(Evidence::new(State::Disabled, vec![])); }
        let _guards = crate::launch::admit(&launch, service)
            .map_err(|_| anyhow::anyhow!("Application or interpreter is unavailable or untrusted"))?;
        let claim = Claim::from_launch(&launch)
            .map_err(|_| anyhow::anyhow!("Application file identity cannot be verified"))?;
        inspect_inner(&launch, &claim, &reservations, cancel)
    }) {
        Ok(evidence) => evidence,
        Err(error) => Evidence::unavailable(&error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn internal_roles_require_exact_argument_shape() {
        let role = |line: &str| internal_role(&args(line).unwrap());
        assert!(role("monitor.exe --desktop-supervisor --separate"));
        assert!(role("monitor.exe --native-picker file"));
        assert!(!role("monitor.exe --native-picker wrong"));
        assert!(!role("monitor.exe arbitrary --desktop-supervisor"));
        assert!(!role("monitor.exe --desktop-supervisor extra"));
        assert!(!role("monitor.exe --version"));
    }
    #[test]
    fn external_evidence_admission_is_fail_closed() {
        for state in [State::RunningElsewhere, State::RunningManaged, State::PossibleDuplicate, State::DiscoveryUnavailable] {
            assert!(Evidence::new(state, vec![]).block_message().is_some());
        }
        for state in [State::Clear, State::Unconfigured, State::Disabled] {
            assert!(Evidence::new(state, vec![]).block_message().is_none());
        }
    }
    #[test]
    fn native_mi_self_matches_handle_scope_and_creation() {
        // Parallel unit tests start real launches that also hold scan slots.
        bounded_request(&AtomicBool::new(false), true, |cancel| {
            let scope = Scope::process(unsafe { GetCurrentProcess() })?;
            let rows = query(scope.session, cancel)?;
            let row = rows.iter().find(|r| r.pid == std::process::id()).context("native MI did not return current process")?;
            ensure!(row.command.as_deref().and_then(args).is_some(), "native MI self command line missing");
            ensure!(matches!(live(row, &scope), Live::Verified { .. }),
                "MI self creation, image or account identity could not be verified");
            Ok(())
        }).unwrap();
    }
    #[test]
    fn provider_timestamp_respects_offset_and_microsecond_precision() {
        let stamp = |hour, utc| MI_Datetime { isTimestamp: 1, u: MI_Datetime_0 {
            timestamp: MI_Timestamp { year: 2026, month: 12, day: 15, hour, minute: 5, second: 6,
                microseconds: 123456, utc },
        }};
        let utc = timestamp(stamp(11, 0)).unwrap();
        assert_eq!(timestamp(stamp(12, 60)), Some(utc));
        assert_eq!(timestamp(stamp(6, -300)), Some(utc));
        assert_eq!(utc % 10_000_000, 1_234_560);
        assert!(ordinal_case_equal("Übung.PY", "übung.py"));
    }

    #[test]
    fn script_entrypoints_use_positions_not_arbitrary_arguments() {
        let argv = |line: &str| args(line).unwrap();
        let python = argv(r#"python.exe -I "C:\Scripts\a.py" "C:\Scripts\b.py""#);
        assert!(matches!(entrypoint(TargetKind::Python, &python), Entrypoint::File(r"C:\Scripts\a.py")));
        let module = argv(r#"python.exe -m other "C:\Scripts\a.py""#);
        assert!(matches!(entrypoint(TargetKind::Python, &module), Entrypoint::Other));
        let shell = argv(r#"pwsh.exe -NoProfile -File "C:\Scripts\b.ps1" "C:\Scripts\a.ps1""#);
        assert!(matches!(entrypoint(TargetKind::PowerShell, &shell), Entrypoint::File(r"C:\Scripts\b.ps1")));
    }
}
