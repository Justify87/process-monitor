//! Windows 10 1809+ atomic job assignment and native ConPTY.
//! All raw handles are scoped here; the rest of the app uses safe OwnedHandle.
use crate::{launch::{ResolvedLaunch, quote}, terminal::{Output, Terminal}};
use anyhow::{Result, Context, ensure};
use std::{
    ffi::{OsStr, c_void},
    fs::File,
    io,
    mem::{size_of, size_of_val, zeroed},
    os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, GENERIC_READ, GENERIC_WRITE, WAIT_OBJECT_0},
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
    System::{
        JobObjects::*,
        Pipes::CreatePipe,
        Threading::*,
    },
};

// ProcThreadAttributeValue(13, FALSE, TRUE, FALSE): JOB_LIST.
// The explicit value also works with SDK bindings that omit this macro.
const JOB_LIST: usize = 0x0002_000D;
const PSEUDOCONSOLE: usize = 0x0002_0016;

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}
fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() || h as isize == -1 { return Err(io::Error::last_os_error()); }
    // SAFETY: caller transfers a newly acquired, non-pseudo handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}

struct Attributes {
    // usize allocation ensures sufficient alignment; moving Vec does not move its buffer.
    _storage: Vec<usize>,
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
}
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size); }
        if size == 0 { return Err(io::Error::last_os_error()); }
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let ptr = storage.as_mut_ptr().cast();
        unsafe { check(InitializeProcThreadAttributeList(ptr, 2, 0, &mut size))?; }
        Ok(Self { _storage: storage, ptr })
    }
    fn set_terminal(&self, handle: isize) -> io::Result<()> {
        // Unlike JOB_LIST, the pseudoconsole attribute takes the HPCON value, not its address.
        unsafe { check(UpdateProcThreadAttribute(self.ptr, 0, PSEUDOCONSOLE, handle as *const c_void, size_of::<isize>(), null_mut(), null_mut())) }
    }
    fn set_handles(&self, attr: usize, handles: &mut [HANDLE]) -> io::Result<()> {
        // The caller keeps the backing handle arrays alive through CreateProcessW.
        unsafe { check(UpdateProcThreadAttribute(self.ptr, 0, attr, handles.as_mut_ptr().cast(), size_of_val(handles), null_mut(), null_mut())) }
    }
}
impl Drop for Attributes {
    fn drop(&mut self) { unsafe { DeleteProcThreadAttributeList(self.ptr); } }
}

fn kill_on_close_job() -> Result<OwnedHandle> {
    let handle = owned(unsafe { CreateJobObjectW(null(), null()) }).context("create job")?;
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        check(SetInformationJobObject(handle.as_raw_handle(), JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(), size_of_val(&limits) as u32)).context("set job limits")?;
    }
    Ok(handle)
}

/// A separately owned, atomically assigned native picker process. This
/// job never has a managed application entry or pseudoconsole.
pub(crate) struct PickerJob {
    handle: OwnedHandle,
    root: OwnedHandle,
    thread: Option<OwnedHandle>,
    pub pid: u32,
}
impl PickerJob {
    pub fn launch(kind: &str) -> Result<(Self, File)> {
        ensure!(matches!(kind, "file" | "folder" | "runtime"), "invalid native picker role");
        let exe = std::env::current_exe().context("resolve native picker executable")?;
        let command = format!("{} --native-picker {kind}", quote(exe.to_str().context("non-Unicode executable path")?));
        let mut command = wide(OsStr::new(&command));
        let exe = wide(exe.as_os_str());
        let handle = kill_on_close_job()?;
        let mut read = null_mut();
        let mut write = null_mut();
        // Non-inheritable by default; only the two explicit child endpoints
        // are marked inheritable and included in HANDLE_LIST.
        unsafe { check(CreatePipe(&mut read, &mut write, null(), 0))?; }
        let read = owned(read)?;
        let write = owned(write)?;
        use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
        unsafe { check(SetHandleInformation(write.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT))?; }
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(), bInheritHandle: 1 };
        let nul = owned(unsafe { CreateFileW(wide(OsStr::new("NUL")).as_ptr(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, null_mut()) })?;
        let mut job_handles = [handle.as_raw_handle()];
        let mut inherited = [write.as_raw_handle(), nul.as_raw_handle()];
        let attrs = Attributes::new()?;
        attrs.set_handles(JOB_LIST, &mut job_handles).context("assign native picker job atomically")?;
        const HANDLE_LIST: usize = 0x0002_0002;
        attrs.set_handles(HANDLE_LIST, &mut inherited).context("restrict native picker handle inheritance")?;
        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = nul.as_raw_handle();
        startup.StartupInfo.hStdOutput = write.as_raw_handle();
        startup.StartupInfo.hStdError = nul.as_raw_handle();
        startup.lpAttributeList = attrs.ptr;
        let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
        unsafe { check(CreateProcessW(exe.as_ptr(), command.as_mut_ptr(), null(), null(), 1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_SUSPENDED, null(), null(),
            &startup.StartupInfo, &mut info)) }.context("launch isolated native picker")?;
        let root = owned(info.hProcess)?;
        let thread = owned(info.hThread)?;
        drop(write);
        drop(nul);
        Ok((Self { handle, root, thread: Some(thread), pid: info.dwProcessId }, File::from(read)))
    }
    /// Creation already assigned the job; resume only once the result reader
    /// and cancellation observation are ready. No unowned running interval.
    pub fn start(&mut self) -> Result<()> {
        let thread = self.thread.take().context("native picker already started")?;
        ensure!(unsafe { ResumeThread(thread.as_raw_handle()) } == 1,
            "resume native picker: {}", io::Error::last_os_error());
        Ok(())
    }
    pub fn process(&self) -> HANDLE { self.root.as_raw_handle() }
    pub fn exit_code(&self) -> Result<u32> {
        let mut code = 0;
        unsafe { check(GetExitCodeProcess(self.process(), &mut code))?; }
        Ok(code)
    }
    pub fn terminate(&self) -> Result<()> {
        unsafe { check(TerminateJobObject(self.handle.as_raw_handle(), 1)) }.context("terminate native picker job")?;
        ensure!(unsafe { WaitForSingleObject(self.process(), 5000) } == WAIT_OBJECT_0,
            "native picker process termination was not observed");
        Ok(())
    }
}

// Non-owning membership view. The only job handle remains in Job. A
// membership query holds this small lock for IsProcessInJob; Drop clears
// the view under the same lock before closing the handle. No observer can
// extend the handle lifetime or defeat JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
pub(crate) struct Membership(std::sync::Mutex<Option<usize>>);
impl Membership {
    pub(crate) fn contains(&self, process: &OwnedHandle) -> io::Result<bool> {
        let handle = self.0.lock().map_err(|_| io::Error::other("job membership unavailable"))?;
        let Some(raw) = *handle else { return Ok(false); };
        let mut member = 0;
        unsafe { check(IsProcessInJob(process.as_raw_handle(), raw as HANDLE, &mut member))?; }
        Ok(member != 0)
    }
}
pub struct Job {
    handle: OwnedHandle,
    membership: std::sync::Arc<Membership>,
    root: OwnedHandle,
    pub pid: u32,
    // Dropped after the job/root handles; the reader drains the final frame.
    _terminal: Terminal,
}
impl Job {
    pub fn launch(p: &ResolvedLaunch, history: &std::sync::Arc<crate::history::History>, updates: Output) -> Result<Self> {
        let mut cmd = wide(OsStr::new(&p.command_line));
        let exe = wide(p.executable.as_os_str());
        let cwd = wide(p.cwd.as_os_str());
        let env = crate::environment::block(&p.env)?;
        let (env_ptr, env_flag) = env.as_ref().map_or((null(), 0), |block| (block.as_ptr().cast::<c_void>(), CREATE_UNICODE_ENVIRONMENT));
        let handle = kill_on_close_job()?;

        let mut terminal = Terminal::new(history, &p.id, &p.name, p.action.as_ref().map(|(id, name)| (id.as_str(), name.as_str())), updates)?;
        let mut job_handles = [handle.as_raw_handle()];
        let attrs = Attributes::new()?;
        attrs.set_handles(JOB_LIST, &mut job_handles).context("atomic job assignment requires Windows 10+")?;
        attrs.set_terminal(terminal.handle).context("attach native pseudoconsole")?;
        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Windows may implicitly duplicate redirected parent stdio even with
        // bInheritHandles=FALSE when STARTF_USESTDHANDLES is absent.
        // Explicit NULL standard handles let ConPTY establish all three console
        // handles, including when the monitor itself runs with redirected I/O.
        // Microsoft Terminal #11276 / #15814 documents this native behavior.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = attrs.ptr;
        let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
        // Native ConPTY supplies console handles without a visible host or
        // inherited redirected stdio. EXEs are still launched directly.
        let result = unsafe {
            check(CreateProcessW(exe.as_ptr(), cmd.as_mut_ptr(), null(), null(), 0, EXTENDED_STARTUPINFO_PRESENT | env_flag, env_ptr, cwd.as_ptr(), &startup.StartupInfo, &mut info))
        };
        terminal.release_endpoints();
        result.context("launch configured process with ConPTY")?;
        // Both handles are returned by successful CreateProcessW.
        let root = owned(info.hProcess)?;
        let _thread = owned(info.hThread)?;
        let membership = std::sync::Arc::new(Membership(std::sync::Mutex::new(Some(handle.as_raw_handle() as usize))));
        Ok(Self { handle, membership, root, pid: info.dwProcessId, _terminal: terminal })
    }

    pub(crate) fn membership(&self) -> std::sync::Weak<Membership> {
        std::sync::Arc::downgrade(&self.membership)
    }

    pub fn active(&self) -> io::Result<u32> {
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        unsafe { check(QueryInformationJobObject(self.handle.as_raw_handle(), JobObjectBasicAccountingInformation, (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(), size_of_val(&info) as u32, null_mut()))?; }
        Ok(info.ActiveProcesses)
    }
    pub fn root_pid(&self) -> io::Result<Option<u32>> {
        match unsafe { WaitForSingleObject(self.root.as_raw_handle(), 0) } {
            0 => Ok(None),
            258 => Ok(Some(self.pid)),
            _ => Err(io::Error::last_os_error()),
        }
    }
    pub fn exit_code(&self) -> io::Result<u32> {
        let mut code = 0;
        unsafe { check(GetExitCodeProcess(self.root.as_raw_handle(), &mut code))?; }
        Ok(code)
    }
    pub fn stop(&self) -> io::Result<()> {
        unsafe { check(TerminateJobObject(self.handle.as_raw_handle(), 1)) }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        *self.membership.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::{Duration, Instant}};
    #[test]
    fn quotes_trailing_backslashes_and_quotes() {
        assert_eq!(quote(r"C:\path\"), r#""C:\path\\""#);
        assert_eq!(quote("a\"b"), r#""a\"b""#);
        assert_eq!(quote(""), "\"\"");
    }
    #[test]
    fn suspended_picker_is_atomically_assigned_and_can_be_cancelled_before_initialization() {
        // The current executable is the test harness: never resume it.
        // This is a real OS test of the production creation/termination path.
        let (picker, _pipe) = PickerJob::launch("file").unwrap();
        let mut assigned = 0;
        unsafe { check(IsProcessInJob(picker.process(), picker.handle.as_raw_handle(), &mut assigned)).unwrap(); }
        assert_ne!(assigned, 0);
        assert_eq!(unsafe { WaitForSingleObject(picker.process(), 0) }, 258);
        picker.terminate().unwrap();
        assert_eq!(unsafe { WaitForSingleObject(picker.process(), 0) }, WAIT_OBJECT_0);
    }
    #[test]
    fn membership_view_does_not_keep_native_job_alive() {
        let dir = std::env::temp_dir().join(format!("pm-membership-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let system = crate::launch::system_directory().unwrap();
        let p = crate::config::ProcessConfig { id:"membership".into(), name:"Membership".into(),
            program:system.join("PING.EXE"), runtime:None, cwd:system,
            args:vec!["-n".into(),"63".into(),"127.0.0.1".into()], autostart:false,
            restart_policy:crate::config::RestartPolicy::Never, allow_multiple_instances:false, env:Default::default(), child: None, action: Vec::new(), web_url: None };
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        let job = Job::launch(&crate::launch::resolve(&p, false).unwrap(), &history, crate::terminal::output()).unwrap();
        let view = job.membership().upgrade().unwrap();
        let process = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, job.pid) }).unwrap();
        assert!(view.contains(&process).unwrap());
        assert_eq!(unsafe { WaitForSingleObject(process.as_raw_handle(), 0) }, 258);
        // Keep the observer view alive throughout native job destruction.
        drop(job);
        assert_eq!(unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) }, WAIT_OBJECT_0);
        assert!(!view.contains(&process).unwrap());
        drop(process); drop(view); drop(history);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => break,
                Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline =>
                    thread::sleep(Duration::from_millis(50)),
                Err(e) => panic!("test directory cleanup failed: {e}"),
            }
        }
    }
    #[test]
    fn batch_descendant_remains_tracked_after_root_exits() {
        let dir = std::env::temp_dir().join(format!("pm-job-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("child.cmd");
        std::fs::write(&script, "@echo off\r\nstart \"\" /b ping.exe -n 60 127.0.0.1\r\nexit /b 0\r\n").unwrap();
        let p = crate::config::ProcessConfig { id:"test".into(), name:"Test".into(), program:script, runtime: None, cwd:dir.clone(), args:vec![], autostart:false, restart_policy: crate::config::RestartPolicy::Never, allow_multiple_instances: false, env:Default::default(), child: None, action: Vec::new(), web_url: None };
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        let job = Job::launch(&crate::launch::resolve(&p, false).unwrap(), &history, crate::terminal::output()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while job.root_pid().unwrap().is_some() && Instant::now() < deadline { thread::sleep(Duration::from_millis(50)); }
        assert!(job.root_pid().unwrap().is_none());
        assert!(job.active().unwrap() > 0);
        job.stop().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while job.active().unwrap() > 0 && Instant::now() < deadline { thread::sleep(Duration::from_millis(50)); }
        assert_eq!(job.active().unwrap(), 0);
        drop(job);
        // Windows may report zero active job processes before all inherited
        // file handles are released. Retry transient sharing/lock violations
        // only; all process-lifetime assertions above remain strict.
        let cleanup_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => break,
                Err(e) if matches!(e.raw_os_error(), Some(32 | 33))
                    && Instant::now() < cleanup_deadline =>
                {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(e) => panic!("test directory cleanup failed: {e}"),
            }
        }
    }
}
