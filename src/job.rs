//! Windows 10 1809+ atomic job assignment and native ConPTY.
//! All raw handles are scoped here; the rest of the app uses safe OwnedHandle.
use crate::{config::ProcessConfig, terminal::{Output, Terminal}};
use anyhow::{Result, Context, ensure};
use std::{
    ffi::{OsStr, c_void},
    io,
    mem::{size_of, size_of_val, zeroed},
    os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::*,
        SystemInformation::GetSystemDirectoryW,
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

// Standard Windows CRT argument quoting, including trailing backslashes.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                slashes = 0;
                out.push(c);
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

fn command(p: &ProcessConfig) -> Result<(PathBuf, String)> {
    let path = p.program.to_str().context("non-Unicode program path")?;
    if p.program.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        let mut cmd = quote(path);
        for arg in &p.args { cmd.push(' '); cmd.push_str(&quote(arg)); }
        return Ok((p.program.clone(), cmd));
    }
    // Never resolve cmd.exe through PATH or a user-controlled COMSPEC.
    let mut buf = vec![0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    ensure!(len > 0 && len < buf.len(), "cannot resolve Windows system directory");
    let exe = PathBuf::from(String::from_utf16(&buf[..len])?).join("cmd.exe");
    let cmd = format!("{} /D /V:OFF /S /C \"\"{}\"\"", quote(exe.to_str().context("system path")?), path);
    Ok((exe, cmd))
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

pub struct Job {
    handle: OwnedHandle,
    root: OwnedHandle,
    pub pid: u32,
    // Dropped after the job/root handles; the reader drains the final frame.
    _terminal: Terminal,
}
impl Job {
    pub fn launch(p: &ProcessConfig, history: &std::sync::Arc<crate::history::History>, updates: Output) -> Result<Self> {
        let (exe, cmd) = command(p)?;
        let mut cmd = wide(OsStr::new(&cmd));
        let exe = wide(exe.as_os_str());
        let cwd = wide(p.cwd.as_os_str());
        let env = crate::environment::block(&p.env)?;
        let (env_ptr, env_flag) = env.as_ref().map_or((null(), 0), |block| (block.as_ptr().cast::<c_void>(), CREATE_UNICODE_ENVIRONMENT));
        let handle = owned(unsafe { CreateJobObjectW(null(), null()) }).context("create job")?;
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            check(SetInformationJobObject(handle.as_raw_handle(), JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(), size_of_val(&limits) as u32)).context("set job limits")?;
        }

        let mut terminal = Terminal::new(history, &p.id, &p.name, updates)?;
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
        Ok(Self { handle, root, pid: info.dwProcessId, _terminal: terminal })
    }

    pub fn owns(&self, pid: u32, created: u64) -> bool {
        let Some((process, actual, _)) = crate::discovery::live(pid) else { return false; };
        let mut member = 0;
        actual == created && unsafe { IsProcessInJob(process.as_raw_handle(), self.handle.as_raw_handle(), &mut member) } != 0 && member != 0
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
    fn batch_descendant_remains_tracked_after_root_exits() {
        let dir = std::env::temp_dir().join(format!("pm-job-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("child.cmd");
        std::fs::write(&script, "@echo off\r\nstart \"\" /b ping.exe -n 60 127.0.0.1\r\nexit /b 0\r\n").unwrap();
        let p = ProcessConfig { id:"test".into(), name:"Test".into(), program:script, cwd:dir.clone(), args:vec![], autostart:false, autorestart:false, env: Default::default(), detection: crate::discovery::Detection::disabled() };
        let history = crate::history::History::open(dir.join("terminal-history"), 256);
        let job = Job::launch(&p, &history, crate::terminal::output()).unwrap();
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
