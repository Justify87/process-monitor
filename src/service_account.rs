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
    // SCM may return the local-account spelling .\\User instead of the
    // canonical MACHINE\\User. Resolve the local name, then verify the
    // returned domain and account kind; never accept an arbitrary domain.
    let machine = computer()?;
    let typed = name.to_str().context("non-Unicode registered account")?;
    let local = match typed.split_once('\\') {
        Some((domain, user)) if domain == "." || OsStr::new(domain).eq_ignore_ascii_case(&machine) => user,
        None => typed,
        _ => anyhow::bail!("registered service account is not a local user"),
    };
    ensure!(!local.is_empty() && !local.contains(['\\', '@', '\0']), "invalid registered local account");
    let account = wide(OsStr::new(local));
    if unsafe { LookupAccountNameW(null(), account.as_ptr(), sid.as_mut_ptr().cast(), &mut n,
        domain.as_mut_ptr(), &mut d, &mut kind) } == 0 {
        return Err(std::io::Error::last_os_error()).context("resolve registered local service account");
    }
    ensure!(kind == SidTypeUser && os(&domain).eq_ignore_ascii_case(&machine),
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
        Ok(Some(Self::from_credentials(&typed, password)?))
    }
    fn from_credentials(typed: &str, password: Password) -> Result<Self> {
        let machine = computer()?.into_string().map_err(|_| anyhow::anyhow!("invalid computer name"))?;
        let name = match typed.split_once('\\') {
            Some((domain, name)) if domain == "." || domain.eq_ignore_ascii_case(&machine) => name,
            None => typed,
            _ => anyhow::bail!("Choose a local Windows user account, not a domain account"),
        };
        ensure!(!name.is_empty() && !name.contains(['\\', '@', '\0']), "invalid local account name");
        ensure!(!text(&password.0).is_empty(), "a nonempty service account password is required");
        let canonical = OsString::from(format!("{machine}\\{name}"));
        let sid = sid_for(&canonical)?;
        Ok(Self { name: canonical, sid, password: Some(password), local_user: Some(name.into()) })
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::{Path, PathBuf}, time::{Duration, Instant}};
    use windows_service::{service::{ServiceAccess, ServiceStartType, ServiceState},
        service_manager::{ServiceManager, ServiceManagerAccess}};
    use windows_sys::Win32::{
        NetworkManagement::NetManagement::{NetUserAdd, NetUserDel, USER_INFO_1, USER_PRIV_USER, UF_SCRIPT, UF_NORMAL_ACCOUNT},
        Security::{ImpersonateLoggedOnUser, RevertToSelf},
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    // No password is passed to a subprocess or emitted into test evidence.
    struct TestUser(Vec<u16>);
    impl Drop for TestUser {
        fn drop(&mut self) {
            let code = unsafe { NetUserDel(null(), self.0.as_ptr()) };
            if code != 0 { eprintln!("disposable account cleanup failed ({code})"); }
        }
    }
    fn disposable_user() -> Result<(TestUser, Account)> {
        let random = crate::config::random_token()?;
        let name = format!("pm-ci-{}", &random[..12]);
        let mut user = wide(OsStr::new(&name));
        let mut password = Password(wide(OsStr::new(&format!("Pm9!{}", crate::config::random_token()?))));
        let mut info: USER_INFO_1 = unsafe { zeroed() };
        info.usri1_name = user.as_mut_ptr();
        info.usri1_password = password.0.as_mut_ptr();
        info.usri1_priv = USER_PRIV_USER;
        info.usri1_flags = UF_SCRIPT | UF_NORMAL_ACCOUNT;
        let mut parameter = 0;
        let code = unsafe { NetUserAdd(null(), 1, (&info as *const USER_INFO_1).cast(), &mut parameter) };
        ensure!(code == 0, "create disposable local account ({code}, parameter {parameter})");
        let cleanup = TestUser(user);
        Ok((cleanup, Account::from_credentials(&name, password)?))
    }
    fn impersonate(account: &Account, check: impl FnOnce() -> Result<()>) -> Result<()> {
        let user = wide(account.local_user.as_ref().context("missing local account")?);
        let domain = wide(OsStr::new("."));
        let mut token = null_mut();
        ensure!(unsafe { LogonUserW(user.as_ptr(), domain.as_ptr(),
            account.password.as_ref().context("missing test password")?.0.as_ptr(),
            LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, &mut token) } != 0,
            "network logon for native access check");
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        ensure!(unsafe { ImpersonateLoggedOnUser(token.as_raw_handle()) } != 0, "impersonate disposable account");
        struct Revert;
        impl Drop for Revert { fn drop(&mut self) {
            assert_ne!(unsafe { RevertToSelf() }, 0, "restore CI identity");
        } }
        let _revert = Revert;
        check()
    }
    struct Installation { root: PathBuf, stage: PathBuf, installed: bool }
    impl Drop for Installation {
        fn drop(&mut self) {
            if self.installed { let _ = crate::service::uninstall(); }
            if self.root.exists() { let _ = fs::remove_dir_all(&self.root); }
            if self.stage.exists() { let _ = fs::remove_dir_all(&self.stage); }
        }
    }
    #[test]
    #[ignore = "requires a disposable elevated GitHub-hosted Windows runner and the tested release EXE"]
    fn dedicated_service_native_contract() -> Result<()> {
        ensure!(std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
            "refusing to alter a non-disposable Windows host");
        require_elevated()?;
        let root = service_security::root()?;
        ensure!(!root.exists(), "refusing to alter existing service storage");
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
        match manager.open_service("ProcessMonitor", ServiceAccess::QUERY_CONFIG) {
            Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(1060) => {},
            _ => anyhow::bail!("refusing to alter an existing SCM registration"),
        }
        let (_dedicated_user, account) = disposable_user().context("create and resolve dedicated account")?;
        let (_ordinary_user, ordinary) = disposable_user().context("create and resolve ordinary account")?;
        let dot = OsString::from(format!(".\\{}", account.local_user.as_ref().unwrap().to_string_lossy()));
        ensure!(sid_for(&dot)? == account.sid, "SCM local account spelling does not resolve to same SID");
        // A newly created normal user must not have service logon by default.
        let denied = |a: &Account| -> Result<()> {
            let err = a.logon(LOGON32_LOGON_SERVICE).expect_err("unexpected service logon right");
            ensure!(err.downcast_ref::<std::io::Error>().and_then(|e| e.raw_os_error()) == Some(1385),
                "service logon denied for unexpected reason");
            Ok(())
        };
        denied(&account)?;
        let grant = account.service_right()?.context("expected newly assigned service right")?;
        account.logon(LOGON32_LOGON_SERVICE)?;
        drop(grant);
        denied(&account)?;
        let bytes = fs::read(Path::new("target/release/process-monitor.exe"))?;
        let stage = root.parent().context("Program Files parent")?
            .join(format!("pm-ci-{}", crate::config::random_token()?));
        let mut cleanup = Installation { root, stage, installed: false };
        let image = service_security::stage_test_image(&cleanup.stage, &bytes)?;
        let sid = account.sid.clone();
        let name = account.name.clone();
        // Keep a second native credential buffer only in this test process.
        let check_account = Account::from_credentials(
            account.local_user.as_ref().unwrap().to_str().unwrap(),
            Password(account.password.as_ref().unwrap().0.clone()))?;
        // Use the real tested executable, actual SCM account and the same
        // protected PS1 resolver. No additional product process role.
        let script = cleanup.stage.join("dedicated-fixture.ps1");
        service_security::stage_test_file(&script,
            b"param([switch]$KeepAlive)\r\nWrite-Output 'ULR_DEDICATED_FIXTURE_OK'\r\nif ($KeepAlive) { Start-Sleep -Seconds 90 }\r\nexit 0\r\n")?;
        let source = cleanup.stage.join("source.toml");
        let mut candidate = crate::config::Config::initial()?;
        candidate.port = 8787;
        candidate.process.push(crate::config::ProcessConfig {
            id: "dedicated-observation".into(), name: "Dedicated observation fixture".into(),
            program: script, runtime: Some(crate::launch::system_directory()?.join(r"WindowsPowerShell\v1.0\powershell.exe")),
            cwd: cleanup.stage.clone(), args: vec!["-KeepAlive".into()], autostart: true, restart_policy: crate::config::RestartPolicy::Never, allow_multiple_instances: false, env: Default::default(), child: None,
        });
        let mut inspect = candidate.process[0].clone();
        inspect.id = "dedicated-check".into();
        inspect.name = "Dedicated identity check".into();
        inspect.autostart = false;
        inspect.args.clear();
        candidate.process.push(inspect);
        service_security::stage_test_file(&source, toml::to_string_pretty(&candidate)?.as_bytes())?;
        crate::service::install_as(&image, Some(&source), account).context("provision and register dedicated account")?;
        cleanup.installed = true;
        check_account.logon(LOGON32_LOGON_SERVICE)?;
        let actual_image = service_security::image()?;
        let config = service_security::config()?;
        ensure!(fs::read(&actual_image)? == bytes, "SCM executable differs from release candidate");
        let service = manager.open_service("ProcessMonitor", ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS)?;
        let registered = service.query_config()?;
        let registered_account = registered.account_name.as_ref().context("missing SCM account")?;
        ensure!(sid_for(registered_account)? == sid && sid_for(&name)? == sid
            && registered.start_type == ServiceStartType::OnDemand, "dedicated account or start type mismatch");
        impersonate(&check_account, || {
            ensure!(fs::File::open(&config).is_ok(), "service user cannot read own config");
            ensure!(fs::OpenOptions::new().write(true).open(&actual_image).is_err(), "service user may replace its executable");
            Ok(())
        })?;
        impersonate(&ordinary, || {
            ensure!(fs::File::open(&actual_image).is_ok(), "ordinary user cannot read protected EXE");
            ensure!(fs::File::open(&config).is_err(), "ordinary user can read service credential");
            ensure!(fs::OpenOptions::new().write(true).open(&actual_image).is_err(), "ordinary user can write service image");
            Ok(())
        })?;
        use crate::service::AdminAction::*;
        crate::service::manage_registered(Automatic)?;
        ensure!(service.query_config()?.start_type == ServiceStartType::AutoStart, "automatic SCM state");
        crate::service::manage_registered(Manual)?;
        ensure!(service.query_config()?.start_type == ServiceStartType::OnDemand, "manual SCM state");
        crate::service::manage_registered(Start)?;
        let status = service.query_status()?;
        ensure!(status.current_state == ServiceState::Running, "dedicated service not running");
        let pid = status.process_id.context("missing dedicated service PID")?;
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        ensure!(!process.is_null(), "open actual dedicated service");
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        let mut token = null_mut();
        ensure!(unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) } != 0, "query actual service token");
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        ensure!(non_admin_sid(token.as_raw_handle())? == sid, "SCM process ran under wrong principal");
        let history_dir = config.parent().context("missing service data directory")?.join("logs").join("terminal-history");
        let observation_deadline = Instant::now()+Duration::from_secs(30);
        loop {
            let evidence = fs::read_dir(&history_dir).ok().into_iter().flatten().filter_map(|e| e.ok())
                .filter_map(|e| fs::read(e.path().join("output.vt")).ok()).find(|bytes|
                    bytes.windows(b"ULR_DEDICATED_FIXTURE_OK".len()).any(|w| w == b"ULR_DEDICATED_FIXTURE_OK"));
            if let Some(bytes) = evidence {
                println!("ULR dedicated fixture output: {}", String::from_utf8_lossy(&bytes));
                break;
            }
            ensure!(Instant::now()<observation_deadline, "dedicated PowerShell fixture did not start under the SCM account");
            std::thread::sleep(Duration::from_millis(100));
        }
        // Exercise the product's native MI adapter in the actual SCM
        // process, not an impersonation test or a PowerShell inspection.
        let installed = crate::config::Config::load(&config)?;
        let request_json = |method: &str, path: &str| -> Result<serde_json::Value> {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127,0,0,1], installed.port)), Duration::from_secs(3))?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.set_write_timeout(Some(Duration::from_secs(3)))?;
            write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                installed.port, installed.token)?;
            let mut bytes = Vec::new();
            (&mut stream).take(64 * 1024).read_to_end(&mut bytes)?;
            let response = String::from_utf8(bytes)?;
            ensure!(response.starts_with("HTTP/1.1 200 "), "dedicated native identity HTTP request failed");
            let (_, body) = response.split_once("\r\n\r\n").context("missing identity response body")?;
            Ok(serde_json::from_str(body)?)
        };
        let entries = request_json("GET", "/api/processes")?;
        let root_pid = entries.as_array().context("invalid applications response")?.iter()
            .find(|p| p["id"] == "dedicated-observation").and_then(|p| p["root_pid"].as_u64())
            .context("dedicated native fixture no longer running")?;
        let response = request_json("POST", "/api/processes/dedicated-check/refresh")?;
        let evidence = &response["identity"];
        println!("ULR native MI dedicated SCM: {evidence}");
        ensure!(evidence["state"] == "running_managed"
            && evidence["pids"].as_array().is_some_and(|pids| pids.iter().any(|pid| pid.as_u64() == Some(root_pid))),
            "native MI did not verify actual dedicated account fixture");
        crate::service::manage_registered(Stop)?;
        ensure!(service.query_status()?.current_state == ServiceState::Stopped, "dedicated stop failed");
        drop(service);
        crate::service::manage_registered(Remove)?;
        cleanup.installed = false;
        ensure!(config.exists(), "uninstall deleted protected configuration");
        let deadline = Instant::now()+Duration::from_secs(10);
        loop {
            match manager.open_service("ProcessMonitor", ServiceAccess::QUERY_CONFIG) {
                Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(1060) => break,
                _ => ensure!(Instant::now()<deadline, "dedicated SCM registration remained"),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        fs::remove_dir_all(&cleanup.root)?;
        fs::remove_dir_all(&cleanup.stage)?;
        println!("Dedicated SCM account, actual non-admin token, logon right grant and rollback, private data/EXE denial, automatic/manual/start/stop/remove verified");
        Ok(())
    }
}
