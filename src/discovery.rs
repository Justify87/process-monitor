//! Read-only, on-demand process discovery. Job Objects remain the ownership authority.
use anyhow::{Result, ensure, Context};
use serde::{Deserialize, Serialize};
use std::{path::{Path, PathBuf}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}};
use windows::{core::{BSTR, PCWSTR, w}, Win32::System::{Com::*, Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE}, Variant::VARIANT, Wmi::*}};
use windows_sys::Win32::{Foundation::FILETIME, System::Threading::{OpenProcess, GetProcessTimes, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject}, System::RemoteDesktop::ProcessIdToSessionId, UI::Shell::CommandLineToArgvW};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub executable: PathBuf,
    // A contiguous sequence of complete command-line tokens, not a substring or regex.
    #[serde(default)]
    pub arguments: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Detection {
    pub prevent_duplicates: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<Profile>,
}
impl Default for Detection {
    fn default() -> Self { Self { prevent_duplicates: true, profile: None } }
}
impl Detection {
    #[cfg(test)]
    pub fn disabled() -> Self { Self { prevent_duplicates: false, profile: None } }
    pub fn validate(&self) -> Result<()> {
        if let Some(p) = &self.profile {
            ensure!(p.executable.is_absolute() && p.executable.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")), "detection executable must be an absolute EXE path");
            ensure!(!p.executable.to_string_lossy().contains('\0') && p.arguments.len() <= 32 && p.arguments.iter().all(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0')), "invalid detection arguments");
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome { Clear, External, Ambiguous, Unavailable, Unconfigured, Disabled }
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub outcome: Outcome,
    pub pids: Vec<u32>,
    pub checked_at: u64,
}
impl Report {
    pub fn new(outcome: Outcome, pids: Vec<u32>) -> Self {
        Self { outcome, pids, checked_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() }
    }
    pub fn blocked(&self) -> bool { matches!(self.outcome, Outcome::External | Outcome::Ambiguous | Outcome::Unavailable) }
    pub fn message(&self) -> &'static str {
        match self.outcome {
            Outcome::External => "Matching application is already running; launch blocked.",
            Outcome::Ambiguous => "Possible duplicate; verify the detection profile before starting.",
            Outcome::Unavailable => "Process discovery unavailable; protected launch blocked. Retry or explicitly disable protection.",
            Outcome::Unconfigured => "Batch launcher has no detection profile; external instance protection is not yet available.",
            Outcome::Clear => "No matching process found at the last check.",
            Outcome::Disabled => "Duplicate protection disabled.",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub created: u64,
    pub executable: Option<PathBuf>,
    pub name: String,
    pub same_user: Option<bool>,
    pub arguments: Option<Vec<String>>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub pid: u32,
    pub profile: Profile,
    pub managed: bool,
}

fn path_key(p: &Path) -> String {
    // Normalize ordinary Windows separators and case. Do not resolve relative
    // arguments against the monitor's working directory.
    p.to_string_lossy().replace('/', "\\").trim_start_matches(r"\\?\").to_lowercase()
}
fn same_path(a: &Path, b: &Path) -> bool { path_key(a) == path_key(b) }
fn same_arg(a: &str, b: &str) -> bool {
    if Path::new(a).is_absolute() && Path::new(b).is_absolute() { same_path(Path::new(a), Path::new(b)) }
    else { a == b }
}
fn contiguous(need: &[String], args: &[String]) -> bool {
    need.is_empty() || args.windows(need.len()).any(|w| w.iter().zip(need).all(|(a,b)| same_arg(a,b)))
}
fn exe_config(p: &crate::config::ProcessConfig) -> bool {
    p.program.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}
fn identity(p: &crate::config::ProcessConfig) -> Option<(&Path, &[String], bool)> {
    if let Some(profile)=&p.detection.profile {
        Some((&profile.executable,&profile.arguments,false))
    } else if exe_config(p) {
        Some((&p.program,&p.args,true))
    } else { None }
}
// Serialize overlapping launch identities within this supervisor. Keep the
// reservation through the entire owned generation, including teardown.
pub fn conflicts(a: &crate::config::ProcessConfig, b: &crate::config::ProcessConfig) -> bool {
    if !a.detection.prevent_duplicates && !b.detection.prevent_duplicates { return false; }
    if same_path(&a.program,&b.program) && same_path(&a.cwd,&b.cwd)
        && a.args.len()==b.args.len() && contiguous(&a.args,&b.args) { return true; }
    let (Some((ap,aa,ae)),Some((bp,ba,be)))=(identity(a),identity(b)) else { return false; };
    if !same_path(ap,bp) { return false; }
    match (ae,be) {
        (true,true)=>aa.len()==ba.len() && contiguous(aa,ba),
        (true,false)=>contiguous(ba,aa),
        (false,true)=>contiguous(aa,ba),
        (false,false)=>contiguous(aa,ba)||contiguous(ba,aa),
    }
}
static LEASES: std::sync::Mutex<Vec<(u64,crate::config::ProcessConfig)>> = std::sync::Mutex::new(Vec::new());
static NEXT_LEASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub struct Lease(u64);
impl Lease {
    pub fn acquire(p: &crate::config::ProcessConfig) -> Option<Self> {
        let mut leases=LEASES.lock().ok()?;
        if p.detection.prevent_duplicates && leases.iter().any(|(_,other)| conflicts(p,other)) { return None; }
        let id=NEXT_LEASE.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
        leases.push((id,p.clone()));
        Some(Self(id))
    }
    pub fn update(&self,p:&crate::config::ProcessConfig) {
        if let Ok(mut leases)=LEASES.lock() {
            if let Some((_,old))=leases.iter_mut().find(|(id,_)|*id==self.0) { *old=p.clone(); }
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) { if let Ok(mut leases)=LEASES.lock() { leases.retain(|(id,_)|*id!=self.0); } }
}
pub fn evaluate(p: &crate::config::ProcessConfig, rows: &[Process]) -> Report {
    if !p.detection.prevent_duplicates { return Report::new(Outcome::Disabled, vec![]); }
    let (path, args, exact) = if let Some(profile) = &p.detection.profile {
        (&profile.executable, &profile.arguments, false)
    } else if exe_config(p) {
        (&p.program, &p.args, true)
    } else {
        // Narrow launcher-only evidence. Do not interpret shell syntax or
        // claim that an exited launcher proves its children are absent.
        let possible=rows.iter().filter(|row|row.same_user==Some(true) && row.executable.as_ref().and_then(|p|p.file_name()).is_some_and(|n|n.eq_ignore_ascii_case("cmd.exe")) && row.arguments.as_ref().is_some_and(|args|args.iter().any(|a|same_path(Path::new(a),&p.program)))).map(|row|row.pid).collect::<Vec<_>>();
        return if possible.is_empty() { Report::new(Outcome::Unconfigured, vec![]) } else { Report::new(Outcome::Ambiguous, possible) };
    };
    let mut found = Vec::new();
    let mut possible = Vec::new();
    for row in rows {
        if row.pid == std::process::id() || row.same_user == Some(false) { continue; }
        let path_matches = match &row.executable {
            Some(exe) => same_path(path, exe),
            None => {
                if path.file_name().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(&row.name)) { possible.push(row.pid); }
                false
            }
        };
        if !path_matches { continue; }
        if row.same_user != Some(true) || row.created == 0 { possible.push(row.pid); continue; }
        // A shared interpreter or an identical relative invocation cannot establish
        // working-directory identity. Confirmed profiles are explicit user intent.
        if exact && args.is_empty() && !interpreter(path) && row.arguments.as_ref().is_some_and(|a| a.is_empty()) {
            found.push(row.pid);
        } else if let Some(actual) = &row.arguments {
            let matched = if exact { actual.len() == args.len() && contiguous(args, actual) } else { contiguous(args, actual) };
            if matched {
                // Relative entry points and modules on a shared interpreter may
                // describe distinct applications in different working directories.
                if interpreter(path) && !args.iter().any(|a| Path::new(a).is_absolute()) {
                    possible.push(row.pid);
                } else { found.push(row.pid); }
            } else if interpreter(path) && args.iter().any(|a| {
                let pa=Path::new(a);
                script_argument(a) && actual.iter().any(|b| {
                    let pb=Path::new(b);
                    script_argument(b) && (!pa.is_absolute() || !pb.is_absolute())
                        && pa.file_name().zip(pb.file_name()).is_some_and(|(x,y)|x.eq_ignore_ascii_case(y))
                })
            }) { possible.push(row.pid); }
        } else { possible.push(row.pid); }
    }
    if !found.is_empty() { Report::new(Outcome::External, found) }
    else if !possible.is_empty() { Report::new(Outcome::Ambiguous, possible) }
    else { Report::new(Outcome::Clear, vec![]) }
}
fn interpreter(path: &Path) -> bool {
    let name = path.file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    ["python","node","java","cmd","powershell","pwsh","ruby","php","dotnet"].iter().any(|n|name.starts_with(n))
}
pub fn needs_scan(p: &crate::config::ProcessConfig) -> bool {
    p.detection.prevent_duplicates
}
pub fn check(p: &crate::config::ProcessConfig) -> Report {
    if !p.detection.prevent_duplicates {
        return evaluate(p, &[]);
    }
    match bounded_snapshot() {
        Ok(rows) => evaluate(p, &rows),
        Err(_) => Report::new(Outcome::Unavailable, vec![]),
    }
}

// Read only the current Windows session; never request debug privileges.
// WMI supplies command lines, and a live native handle revalidates the image and PID.
struct Com;
impl Drop for Com { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
fn property(obj: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT> {
    let mut v = VARIANT::default();
    unsafe { obj.Get(name, 0, &mut v, None, None)?; }
    Ok(v)
}
fn string(obj: &IWbemClassObject, name: PCWSTR) -> Option<String> {
    let v = property(obj, name).ok()?;
    let b = BSTR::try_from(&v).ok()?;
    let s = b.to_string();
    (!s.is_empty()).then_some(s)
}
fn number(obj: &IWbemClassObject, name: PCWSTR) -> Result<u32> { Ok(u32::try_from(&property(obj,name)?)?) }
fn session(pid: u32) -> Result<u32> {
    let mut session = 0;
    ensure!(unsafe { ProcessIdToSessionId(pid, &mut session) } != 0, "cannot query Windows session");
    Ok(session)
}
pub fn live(pid: u32) -> Option<(OwnedHandle,u64,PathBuf)> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | 0x00100000, 0, pid) };
    if h.is_null() { return None; }
    let h = unsafe { OwnedHandle::from_raw_handle(h) };
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exit = created; let mut kernel = created; let mut user = created;
    if unsafe { GetProcessTimes(h.as_raw_handle(), &mut created, &mut exit, &mut kernel, &mut user) } == 0 { return None; }
    let mut path = vec![0u16; 32768]; let mut n = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(h.as_raw_handle(), 0, path.as_mut_ptr(), &mut n) } == 0 { return None; }
    if unsafe { WaitForSingleObject(h.as_raw_handle(), 0) } != 258 { return None; }
    Some((h, (u64::from(created.dwHighDateTime)<<32)|u64::from(created.dwLowDateTime), PathBuf::from(String::from_utf16_lossy(&path[..n as usize]))))
}
fn parse_command_line(s: &str) -> Option<Vec<String>> {
    use windows_sys::Win32::Foundation::LocalFree;
    if s.is_empty() || s.contains('\0') { return None; }
    let wide: Vec<u16> = s.encode_utf16().chain([0]).collect();
    let mut n = 0;
    let argv = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut n) };
    if argv.is_null() { return None; }
    let mut args = Vec::new();
    for i in 1..n as usize {
        let p = unsafe { *argv.add(i) };
        let mut len = 0;
        while unsafe { *p.add(len) } != 0 { len += 1; }
        args.push(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p,len) }));
    }
    unsafe { LocalFree(argv.cast()); }
    Some(args)
}
fn owner(h: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    use windows_sys::Win32::{Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER}, System::Threading::OpenProcessToken};
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(h, TOKEN_QUERY, &mut token) } == 0 { return None; }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut len = 0;
    unsafe { GetTokenInformation(token.as_raw_handle(),TokenUser,std::ptr::null_mut(),0,&mut len); }
    if len == 0 || len > 65536 { return None; }
    let mut buf = vec![0usize;(len as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token.as_raw_handle(),TokenUser,buf.as_mut_ptr().cast(),len,&mut len) } == 0 { return None; }
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    crate::service_security::sid_string(user.User.Sid).ok()
}

// A WMI provider may block even during ConnectServer. Never let a read-only
// snapshot hold a manager worker or HTTP request indefinitely. Bound both the
// caller wait and the count of outstanding native calls; no persistent thread.
static SCANS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct ScanPermit;
impl Drop for ScanPermit { fn drop(&mut self) { SCANS.fetch_sub(1,std::sync::atomic::Ordering::AcqRel); } }
fn start_scan(deliver: impl FnOnce(Result<Vec<Process>>) + Send + 'static) -> Result<()> {
    use std::sync::atomic::Ordering;
    SCANS.try_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<16).then_some(n+1)).map_err(|_|anyhow::anyhow!("process discovery is busy"))?;
    let permit=ScanPermit;
    std::thread::Builder::new().name("process-discovery".into()).spawn(move||{
        let _permit=permit;
        deliver(snapshot());
    })?;
    Ok(())
}
pub fn bounded_snapshot() -> Result<Vec<Process>> {
    let (tx,rx)=std::sync::mpsc::sync_channel(1);
    start_scan(move |result| { let _=tx.send(result); })?;
    rx.recv_timeout(Duration::from_secs(6)).context("process discovery timed out")?
}
// HTTP requests need no blocking runtime task. A dropped receiver never
// holds the supervisor runtime open; the same native admission limit applies.
pub async fn snapshot_async() -> Result<Vec<Process>> {
    let (tx,rx)=tokio::sync::oneshot::channel();
    start_scan(move |result| { let _=tx.send(result); })?;
    tokio::time::timeout(Duration::from_secs(6),rx).await
        .context("process discovery timed out")?.context("process discovery worker ended")?
}
fn snapshot() -> Result<Vec<Process>> {
    let own_session = session(std::process::id())?;
    // The executable is the product identity, irrespective of its transient
    // tray, supervisor, picker or administration role. Never infer it from
    // a process name or command-line flag supplied by another application.
    let (_,_,own_image) = live(std::process::id()).context("cannot identify monitor image")?;
    let own_user = owner(unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() }).context("cannot identify monitor user")?;
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()?; }
    let _com = Com;
    let locator: IWbemLocator = unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)? };
    let empty = BSTR::new();
    let svc = unsafe { locator.ConnectServer(&BSTR::from("ROOT\\CIMV2"), &empty, &empty, &empty, WBEM_FLAG_CONNECT_USE_MAX_WAIT.0, &empty, None::<&IWbemContext>)? };
    unsafe { CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?; }
    let query = format!("SELECT ProcessId, Name, ExecutablePath, CommandLine, CreationDate FROM Win32_Process WHERE SessionId = {own_session}");
    let en = unsafe { svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query.as_str()), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None::<&IWbemContext>)? };
    let deadline = Instant::now()+Duration::from_secs(5);
    let mut rows = Vec::new();
    loop {
        ensure!(Instant::now()<deadline && rows.len()<8192,"process discovery exceeded its limit");
        let mut item = [None]; let mut count = 0;
        let hr = unsafe { en.Next(250, &mut item, &mut count) };
        hr.ok()?;
        if count == 0 {
            if hr.0 == WBEM_S_FALSE.0 { break; }
            continue;
        }
        let o = item[0].take().context("missing WMI process row")?;
        let pid = number(&o,w!("ProcessId"))?;
        if pid == std::process::id() { continue; }
        let name = string(&o,w!("Name")).unwrap_or_default();
        let image = string(&o,w!("ExecutablePath")).map(PathBuf::from);
        let creation = string(&o,w!("CreationDate"));
        let command = string(&o,w!("CommandLine"));
        // Requery the native identity while the process is still alive. The
        // WMI creation time is checked by matching its microsecond timestamp.
        let Some((h,created,exe)) = live(pid) else {
            rows.push(Process { pid, created:0, executable:image, name, same_user:None, arguments:None });
            continue;
        };
        if same_path(&exe,&own_image) { continue; }
        let same_user = owner(h.as_raw_handle()).map(|sid| sid == own_user);
        if same_user == Some(false) { continue; }
        let trusted = same_user == Some(true) && session(pid).ok()==Some(own_session) && image.as_ref().is_some_and(|p|same_path(p,&exe))
            && creation.as_deref().is_some_and(|s| creation_matches(s,created));
        rows.push(Process { pid, created, executable:Some(exe), name, same_user, arguments:if trusted { command.as_deref().and_then(parse_command_line) } else { None } });
    }
    Ok(rows)
}
// WMI DMTF datetime: yyyymmddHHMMSS.mmmmmm+/-UUU (minutes from UTC).
fn creation_matches(s: &str, filetime: u64) -> bool {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::Time::SystemTimeToFileTime};
    if s.len()!=25 || !s.is_ascii() || &s[14..15]!="." { return false; }
    let parse = |a,b| s.get(a..b)?.parse::<u16>().ok();
    let Some((y,mo,d,h,m,sec,ms,us,off)) = (|| Some((parse(0,4)?,parse(4,6)?,parse(6,8)?,parse(8,10)?,parse(10,12)?,parse(12,14)?,parse(15,18)?,parse(18,21)?,parse(22,25)?)))() else { return false; };
    let sign = match &s[21..22] { "+"=>1i128, "-"=>-1i128, _=>return false };
    let st = SYSTEMTIME { wYear:y,wMonth:mo,wDayOfWeek:0,wDay:d,wHour:h,wMinute:m,wSecond:sec,wMilliseconds:ms };
    let mut ft:FILETIME=unsafe{std::mem::zeroed()};
    if unsafe { SystemTimeToFileTime(&st,&mut ft) }==0 { return false; }
    let ticks = ((u64::from(ft.dwHighDateTime)<<32)|u64::from(ft.dwLowDateTime)) as i128 + i128::from(us)*10 - sign*i128::from(off)*600_000_000;
    (ticks-i128::from(filetime)).abs() < if us == 0 { 10_000 } else { 10 }
}
fn script_argument(a: &str) -> bool {
    Path::new(a).extension().and_then(|s|s.to_str()).is_some_and(|e|matches!(e.to_ascii_lowercase().as_str(),"py"|"pyw"|"js"|"mjs"|"cjs"|"jar"|"ps1"|"bat"|"cmd"|"dll"|"rb"|"php"))
}
pub fn suggested(row: &Process, managed: bool) -> Option<Candidate> {
    let exe = row.executable.clone()?;
    let args = row.arguments.as_ref()?;
    if row.created == 0 || row.same_user != Some(true) { return None; }
    // Suggest entry points only; never export the raw command line or environment.
    let mut selector = Vec::new();
    if let Some(i)=args.iter().position(|a| a=="-m") {
        if let Some(module)=args.get(i+1).filter(|s| !s.is_empty() && s.chars().all(|c|c.is_ascii_alphanumeric()||"._-".contains(c))) { selector=vec!["-m".into(),module.clone()]; }
    }
    if selector.is_empty() {
        if let Some(arg)=args.iter().find(|a| script_argument(a)) {
            selector.push(arg.clone());
        }
    }
    // Generic interpreters with no entry point are not suitable for auto-learning.
    if selector.is_empty() && interpreter(&exe) { return None; }
    Some(Candidate { pid:row.pid,profile:Profile{executable:exe,arguments:selector},managed })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(id: &str, script: &str) -> crate::config::ProcessConfig {
        crate::config::ProcessConfig { id:id.into(), name:id.into(), program:r"C:\Apps\start.cmd".into(), cwd:r"C:\Apps".into(), args:vec![], autostart:false, autorestart:false, env:Default::default(), detection:Detection { prevent_duplicates:true, profile:Some(Profile { executable:r"C:\Python\python.exe".into(), arguments:vec![script.into()] }) } }
    }
    fn row(pid: u32, script: &str) -> Process {
        Process { pid, created:1, executable:Some(r"C:\Python\python.exe".into()), name:"python.exe".into(), same_user:Some(true), arguments:Some(vec![script.into(),"--port".into(),"1234".into()]) }
    }
    #[test] fn distinct_scripts_and_uncertain_relative_paths() {
        let p=config("test",r"C:\Apps\A\main.py");
        let a=row(101,r"C:\Apps\A\main.py");
        let b=row(102,r"C:\Apps\B\main.py");
        assert_eq!(evaluate(&p,&[b.clone()]).outcome,Outcome::Clear);
        let report=evaluate(&p,&[a,b]); assert_eq!(report.outcome,Outcome::External); assert_eq!(report.pids,vec![101]);
        assert_eq!(evaluate(&p,&[row(103,"main.py")]).outcome,Outcome::Ambiguous);
        let mut unknown=row(104,r"C:\Apps\A\main.py"); unknown.arguments=None;
        assert_eq!(evaluate(&p,&[unknown]).outcome,Outcome::Ambiguous);
        let mut foreign=row(105,r"C:\Apps\A\main.py"); foreign.same_user=Some(false);
        assert_eq!(evaluate(&p,&[foreign]).outcome,Outcome::Clear);
    }
    #[test] fn overlapping_profiles_reserve_generation() {
        let a=config("reserve-a",r"C:\Apps\reservation-test.py");
        let mut b=a.clone(); b.id="reserve-b".into(); b.program=r"C:\Apps\other.cmd".into();
        b.detection.profile.as_mut().unwrap().arguments.extend(["--port".into(),"1234".into()]);
        let first=Lease::acquire(&a).unwrap();
        assert!(Lease::acquire(&b).is_none());
        b.detection.prevent_duplicates=false;
        let second=Lease::acquire(&b).unwrap();
        drop(second); drop(first);
        b.detection.prevent_duplicates=true;
        assert!(Lease::acquire(&b).is_some());
    }
    #[test] fn exact_tokens_not_substrings() {
        assert!(contiguous(&["main.py".into()], &["-s".into(),"main.py".into(),"--port".into()]));
        assert!(!contiguous(&["main.py".into()], &["other-main.py".into()]));
        assert!(!contiguous(&["-m".into(),"foo".into()], &["-m".into(),"bar".into(),"foo".into()]));
    }
    #[test] fn windows_command_line_keeps_argument_boundaries() {
        assert_eq!(parse_command_line(r#""C:\My Python\python.exe" -s "C:\My App\main.py" --port 8188"#).unwrap(),["-s",r"C:\My App\main.py","--port","8188"]);
    }
}
