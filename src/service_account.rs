//! Native dedicated-account selection. Passwords are never serialized,
//! passed as arguments or returned to the browser. SCM receives the native
//! credential buffer directly; its storage is the only persistent copy.
use anyhow::{Context, Result, ensure};
use std::{ffi::{c_void, OsStr, OsString}, mem::{size_of, offset_of, zeroed},
    os::windows::{ffi::{OsStrExt, OsStringExt}, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::HANDLE,
    Security::{GetTokenInformation, LookupAccountNameW, LookupAccountSidW, LogonUserW,
        TOKEN_QUERY, TOKEN_USER, TOKEN_GROUPS, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS,
        SID_AND_ATTRIBUTES, TokenUser, TokenGroups, TokenElevation, SidTypeUser,
        LOGON32_LOGON_NETWORK, LOGON32_LOGON_SERVICE, LOGON32_PROVIDER_DEFAULT,
        Authorization::ConvertStringSidToSidW,
        Authentication::Identity::{LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING,
            LsaOpenPolicy, LsaClose, LsaEnumerateAccountRights, LsaFreeMemory,
            LsaAddAccountRights, LsaRemoveAccountRights, LsaNtStatusToWinError,
            POLICY_LOOKUP_NAMES, POLICY_CREATE_ACCOUNT},
        Credentials::*},
    System::{Threading::{OpenProcessToken, GetCurrentProcess}, WindowsProgramming::GetComputerNameW,
        Services::*},
};
use crate::service_security::{self, LOCAL_SERVICE};

fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }
fn text(buf: &[u16]) -> &[u16] { &buf[..buf.iter().position(|&x| x == 0).unwrap_or(buf.len())] }
fn os(buf: &[u16]) -> OsString { OsString::from_wide(text(buf)) }

fn computer() -> Result<OsString> {
    let mut buffer = vec![0u16; 256];
    let mut len = buffer.len() as u32;
    ensure!(unsafe { GetComputerNameW(buffer.as_mut_ptr(), &mut len) } != 0, "resolve local account domain");
    Ok(os(&buffer))
}
fn sid_domain(sid: *mut c_void) -> Result<()> {
    let mut name = vec![0u16; 1024];
    let mut domain = vec![0u16; 1024];
    let (mut n, mut d, mut kind) = (name.len() as u32, domain.len() as u32, 0);
    ensure!(unsafe { LookupAccountSidW(null(), sid, name.as_mut_ptr(), &mut n,
        domain.as_mut_ptr(), &mut d, &mut kind) } != 0, "resolve service account");
    ensure!(kind == SidTypeUser && os(&domain).eq_ignore_ascii_case(&computer()?),
        "Choose a dedicated local Windows user account, not a domain or built-in account");
    Ok(())
}

pub fn sid_for(name: &OsStr) -> Result<String> {
    if name.eq_ignore_ascii_case(r"NT AUTHORITY\LocalService") { return Ok(LOCAL_SERVICE.into()); }
    let mut sid = vec![0usize; 128];
    let mut domain = vec![0u16; 1024];
    let (mut n, mut d, mut kind) = ((sid.len() * size_of::<usize>()) as u32, domain.len() as u32, 0);
    let account = wide(name);
    ensure!(unsafe { LookupAccountNameW(null(), account.as_ptr(), sid.as_mut_ptr().cast(), &mut n,
        domain.as_mut_ptr(), &mut d, &mut kind) } != 0, "resolve registered service account");
    ensure!(kind == SidTypeUser && os(&domain).eq_ignore_ascii_case(&computer()?),
        "registered service account is not a dedicated local user");
    let value = service_security::sid_string(sid.as_mut_ptr().cast())?;
    ensure!(value.starts_with("S-1-5-21-"), "unsupported service account SID");
    Ok(value)
}
fn token_info(handle: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<usize>> {
    let mut bytes = 0u32;
    let probe = unsafe { GetTokenInformation(handle, class, null_mut(), 0, &mut bytes) };
    let error = std::io::Error::last_os_error();
    ensure!(probe == 0 && error.raw_os_error() == Some(122) && bytes != 0 && bytes <= 1024 * 1024,
        "query Windows token size (class {class}): {error}");
    let mut values = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    let mut written = 0u32;
    if unsafe { GetTokenInformation(handle, class, values.as_mut_ptr().cast(), bytes, &mut written) } == 0 {
        return Err(std::io::Error::last_os_error()).context(format!("query Windows token (class {class})"));
    }
    ensure!(written <= bytes, "invalid Windows token size");
    Ok(values)
}
fn current_token() -> Result<OwnedHandle> {
    let mut h = null_mut();
    ensure!(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) } != 0,
        "query current Windows account");
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}
pub fn require_elevated() -> Result<()> {
    let token = current_token()?;
    let mut info: TOKEN_ELEVATION = unsafe { zeroed() };
    let mut written = 0u32;
    if unsafe { GetTokenInformation(token.as_raw_handle(), TokenElevation, (&mut info as *mut TOKEN_ELEVATION).cast(),
        size_of::<TOKEN_ELEVATION>() as u32, &mut written) } == 0 {
        return Err(std::io::Error::last_os_error()).context("query Windows token elevation");
    }
    ensure!(written as usize == size_of::<TOKEN_ELEVATION>() && info.TokenIsElevated != 0,
        "This native service operation requires administrator elevation");
    Ok(())
}
fn non_admin_sid(token: HANDLE) -> Result<String> {
    let user = token_info(token, TokenUser)?;
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let value = service_security::sid_string(sid)?;
    if value != LOCAL_SERVICE {
        ensure!(value.starts_with("S-1-5-21-"), "Service must use LocalService or a dedicated local user");
        sid_domain(sid)?;
    }
    let groups = token_info(token, TokenGroups)?;
    let raw = groups.as_ptr().cast::<TOKEN_GROUPS>();
    let count = unsafe { (*raw).GroupCount } as usize;
    let offset = offset_of!(TOKEN_GROUPS, Groups);
    ensure!(count <= (groups.len()*size_of::<usize>()).saturating_sub(offset)/size_of::<SID_AND_ATTRIBUTES>(),
        "invalid account group information");
    let entries = unsafe { std::slice::from_raw_parts(groups.as_ptr().cast::<u8>().add(offset).cast::<SID_AND_ATTRIBUTES>(), count) };
    for group in entries {
        let sid = service_security::sid_string(group.Sid)?;
        // Include deny-only administrator membership on filtered tokens.
        ensure!(!matches!(sid.as_str(), "S-1-5-32-544" | "S-1-5-32-547" |
            "S-1-5-32-548" | "S-1-5-32-549" | "S-1-5-32-550" | "S-1-5-32-551"),
            "Choose a non-administrative service account without privileged local group membership");
    }
    Ok(value)
}
pub fn current_sid() -> Result<String> {
    non_admin_sid(current_token()?.as_raw_handle())
}

struct Password(Vec<u16>);
impl Drop for Password {
    fn drop(&mut self) {
        for value in &mut self.0 { unsafe { std::ptr::write_volatile(value, 0); } }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}
pub struct Account {
    pub name: OsString,
    pub sid: String,
    password: Option<Password>,
    local_user: Option<OsString>,
}
impl Account {
    pub fn local_service() -> Self {
        Self { name: r"NT AUTHORITY\LocalService".into(), sid: LOCAL_SERVICE.into(),
            password: None, local_user: None }
    }
    pub fn prompt() -> Result<Option<Self>> {
        let mut user = vec![0u16; 514];
        let mut password = Password(vec![0u16; 1024]);
        let caption = wide(OsStr::new("Process Monitor — dedicated service account"));
        let message = wide(OsStr::new("Enter the existing dedicated local non-administrator account (e.g. .\\MonitorUser) and its password. The password goes only to Windows SCM. No credential saving."));
        let target = wide(OsStr::new("ProcessMonitor service account"));
        let info = CREDUI_INFOW { cbSize: size_of::<CREDUI_INFOW>() as u32,
            hwndParent: null_mut(), pszMessageText: message.as_ptr(), pszCaptionText: caption.as_ptr(), hbmBanner: null_mut() };
        let mut save = 0;
        let code = unsafe { CredUIPromptForCredentialsW(&info, target.as_ptr(), null(), 0,
            user.as_mut_ptr(), user.len() as u32, password.0.as_mut_ptr(), password.0.len() as u32, &mut save,
            CREDUI_FLAGS_GENERIC_CREDENTIALS | CREDUI_FLAGS_DO_NOT_PERSIST |
            CREDUI_FLAGS_ALWAYS_SHOW_UI | CREDUI_FLAGS_EXCLUDE_CERTIFICATES) };
        if code == 1223 { return Ok(None); }
        ensure!(code == 0, "Windows credential dialog failed ({code})");
        let typed = String::from_utf16(text(&user))?;
        let machine = computer()?.into_string().map_err(|_| anyhow::anyhow!("invalid computer name"))?;
        let name = match typed.split_once('\\') {
            Some((domain, name)) if domain == "." || domain.eq_ignore_ascii_case(&machine) => name,
            None => typed.as_str(),
            _ => anyhow::bail!("Choose a local Windows user account, not a domain account"),
        };
        ensure!(!name.is_empty() && !name.contains(['\\', '@', '\0']), "invalid local account name");
        ensure!(!text(&password.0).is_empty(), "a nonempty service account password is required");
        let canonical = OsString::from(format!("{machine}\\{name}"));
        let sid = sid_for(&canonical)?;
        let account = Self { name: canonical, sid, password: Some(password), local_user: Some(name.into()) };
        Ok(Some(account))
    }
    fn logon(&self, kind: u32) -> Result<()> {
        let user = wide(self.local_user.as_ref().context("missing dedicated account")?);
        let domain = wide(OsStr::new("."));
        let mut handle = null_mut();
        let password = self.password.as_ref().context("missing native account password")?;
        if unsafe { LogonUserW(user.as_ptr(), domain.as_ptr(), password.0.as_ptr(),
            kind, LOGON32_PROVIDER_DEFAULT, &mut handle) } == 0 {
            return Err(std::io::Error::last_os_error()).context("Windows rejected the dedicated account logon");
        }
        let token = unsafe { OwnedHandle::from_raw_handle(handle) };
        ensure!(non_admin_sid(token.as_raw_handle())? == self.sid, "dedicated account identity changed");
        Ok(())
    }
    pub fn service_right(&self) -> Result<Option<Right>> {
        if self.password.is_none() { return Ok(None); }
        match self.logon(LOGON32_LOGON_SERVICE) {
            Ok(()) => return Ok(None),
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(1385)) => {}
            Err(e) => return Err(e),
        }
        // Verify credentials and non-admin identity *before* adding an account
        // right. If network logon is denied by policy, the administrator must
        // configure service logon explicitly rather than weakening that policy.
        self.logon(LOGON32_LOGON_NETWORK)?;
        let right = Right::grant(&self.sid)?;
        self.logon(LOGON32_LOGON_SERVICE)?;
        Ok(Some(right))
    }
    pub fn register(&self, image: &std::path::Path, config: &std::path::Path) -> Result<()> {
        let image = image.to_str().context("service executable path is not Unicode")?;
        let config = config.to_str().context("service configuration path is not Unicode")?;
        ensure!(!image.contains('"') && !config.contains('"'), "invalid protected service path");
        let command = wide(OsStr::new(&format!("\"{image}\" service \"{config}\"")));
        let service = wide(OsStr::new("ProcessMonitor"));
        let display = wide(OsStr::new("Process Monitor"));
        let name = wide(&self.name);
        let manager = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE) };
        ensure!(!manager.is_null(), "open elevated SCM: {}", std::io::Error::last_os_error());
        let manager = Sc(manager);
        let handle = unsafe { CreateServiceW(manager.0, service.as_ptr(), display.as_ptr(),
            SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG | 0x0001_0000, SERVICE_WIN32_OWN_PROCESS,
            SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL, command.as_ptr(),
            null(), null_mut(), null(), name.as_ptr(),
            self.password.as_ref().map_or(null(), |p| p.0.as_ptr())) };
        ensure!(!handle.is_null(), "create protected service: {}", std::io::Error::last_os_error());
        drop(Sc(handle));
        Ok(())
    }
}
struct Sc(SC_HANDLE);
impl Drop for Sc { fn drop(&mut self) { unsafe { CloseServiceHandle(self.0); } } }

struct Policy(LSA_HANDLE);
impl Drop for Policy { fn drop(&mut self) { unsafe { LsaClose(self.0); } } }
struct Sid(*mut c_void);
impl Drop for Sid { fn drop(&mut self) { unsafe { windows_sys::Win32::Foundation::LocalFree(self.0); } } }
pub struct Right { policy: Policy, sid: Sid, added: bool, keep: bool }
fn service_right_name(buffer: &mut [u16]) -> LSA_UNICODE_STRING {
    LSA_UNICODE_STRING { Length: ((buffer.len()-1)*2) as u16,
        MaximumLength: (buffer.len()*2) as u16, Buffer: buffer.as_mut_ptr() }
}
fn lsa(status: i32, context: &str) -> Result<()> {
    ensure!(status == 0, "{context} ({})", unsafe { LsaNtStatusToWinError(status) });
    Ok(())
}
impl Right {
    fn grant(sid: &str) -> Result<Self> {
        let text = wide(OsStr::new(sid));
        let mut sid = null_mut();
        ensure!(unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut sid) } != 0, "resolve service logon SID");
        let sid = Sid(sid);
        let mut attrs: LSA_OBJECT_ATTRIBUTES = unsafe { zeroed() };
        attrs.Length = size_of::<LSA_OBJECT_ATTRIBUTES>() as u32;
        let mut policy: LSA_HANDLE = 0;
        lsa(unsafe { LsaOpenPolicy(null(), &attrs, (POLICY_LOOKUP_NAMES | POLICY_CREATE_ACCOUNT) as u32, &mut policy) },
            "open local account policy")?;
        let policy = Policy(policy);
        let mut rights = null_mut();
        let mut count = 0;
        let status = unsafe { LsaEnumerateAccountRights(policy.0, sid.0, &mut rights, &mut count) };
        let exists = if status == 0 {
            let entries = if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(rights, count as usize) } };
            let exists = entries.iter().any(|entry| {
                let name = unsafe { std::slice::from_raw_parts(entry.Buffer, usize::from(entry.Length)/2) };
                String::from_utf16_lossy(name).eq_ignore_ascii_case("SeServiceLogonRight")
            });
            unsafe { LsaFreeMemory(rights.cast()); }
            exists
        } else {
            // STATUS_OBJECT_NAME_NOT_FOUND: no explicit account rights yet.
            ensure!(status == 0xc0000034u32 as i32, "query service logon right ({})", unsafe { LsaNtStatusToWinError(status) });
            false
        };
        if !exists {
            let mut buffer = wide(OsStr::new("SeServiceLogonRight"));
            let right = service_right_name(&mut buffer);
            lsa(unsafe { LsaAddAccountRights(policy.0, sid.0, &right, 1) }, "grant only Log on as a service")?;
        }
        Ok(Self { policy, sid, added: !exists, keep: false })
    }
    pub fn commit(mut self) { self.keep = true; }
}
impl Drop for Right {
    fn drop(&mut self) {
        if self.added && !self.keep {
            let mut buffer = wide(OsStr::new("SeServiceLogonRight"));
            let right = service_right_name(&mut buffer);
            let result = unsafe { LsaRemoveAccountRights(self.policy.0, self.sid.0, false, &right, 1) };
            if result != 0 { crate::desktop::show_error("Service setup failed and Windows could not roll back the added Log on as a service right. Review Local Security Policy."); }
        }
    }
}
