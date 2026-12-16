//! Fail-closed local filesystem trust checks for service execution. The
//! service image is never installed from or executed out of a writable download
//! directory. Administrators deliberately stage the single EXE in a protected
//! directory (e.g. Program Files) before requesting service setup.
use anyhow::{Context, Result, ensure};
use std::{ffi::{c_void, OsStr, OsString}, fs::{self, File, OpenOptions},
    io::{Read, Write}, mem::size_of, os::windows::{ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt}, io::{AsRawHandle, FromRawHandle}},
    path::{Component, Path, PathBuf, Prefix}, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{ACL, ACE_HEADER, ACCESS_ALLOWED_ACE, SECURITY_ATTRIBUTES, GetAce,
        OWNER_SECURITY_INFORMATION, DACL_SECURITY_INFORMATION,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT,
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW}},
    Storage::FileSystem::{CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
    UI::Shell::{SHGetKnownFolderPath, FOLDERID_ProgramFiles, FOLDERID_Documents},
    System::Com::CoTaskMemFree,
};

pub const LOCAL_SERVICE: &str = "S-1-5-19";
const ADMIN: &str = "S-1-5-32-544";
const SYSTEM: &str = "S-1-5-18";
const INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const WRITE: u32 = 0x4000_0000 | 0x1000_0000 | 0x0200_0000
    | 0x000d_0000 | 0x0000_0156;
const CREATE_CHILD: u32 = 0x6;
const READ_CONTROL_ATTRIBUTES: u32 = 0x0002_0080;

fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }
struct Local(*mut c_void);
impl Drop for Local { fn drop(&mut self) { unsafe { LocalFree(self.0); } } }

unsafe fn from_wide(ptr: *const u16) -> OsString {
    let mut len = 0;
    unsafe {
        while *ptr.add(len) != 0 { len += 1; }
        OsString::from_wide(std::slice::from_raw_parts(ptr, len))
    }
}
pub fn sid_string(sid: *mut c_void) -> Result<String> {
    ensure!(!sid.is_null(), "missing filesystem security principal");
    let mut ptr = null_mut();
    ensure!(unsafe { ConvertSidToStringSidW(sid, &mut ptr) } != 0,
        "read filesystem security principal");
    let _memory = Local(ptr.cast());
    Ok(unsafe { from_wide(ptr) }.to_string_lossy().into_owned())
}
fn privileged(sid: &str) -> bool { matches!(sid, ADMIN | SYSTEM | INSTALLER) }

// Conservative ACL policy: do not infer safety from a deny ACE that may not
// cover every possible member of an allowed group. Reject unknown ACE forms.
// On intermediate ancestors, creation of a *different* child alone does not
// grant authority over an already protected named child.
fn verify_acl(file: &File, ancestor: bool, private: Option<&str>) -> Result<()> {
    let mut owner = null_mut();
    let mut acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    let code = unsafe { GetSecurityInfo(file.as_raw_handle(), SE_FILE_OBJECT,
        OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
        &mut owner, null_mut(), &mut acl, null_mut(), &mut descriptor) };
    ensure!(code == 0, "cannot inspect filesystem owner and ACL ({code})");
    let _memory = Local(descriptor);
    ensure!(!acl.is_null(), "unrestricted or absent filesystem DACL");
    let owner = sid_string(owner)?;
    ensure!(privileged(&owner) || private == Some(owner.as_str()),
        "filesystem object is owned by a non-administrative principal");
    for i in 0..unsafe { (*acl).AceCount } as u32 {
        let mut raw = null_mut();
        ensure!(unsafe { GetAce(acl, i, &mut raw) } != 0 && !raw.is_null(),
            "cannot inspect filesystem ACE");
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        if header.AceFlags & 8 != 0 || header.AceType == 1 { continue; } // inherit-only / deny
        ensure!(header.AceType == 0 && usize::from(header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>(),
            "unsupported filesystem ACE; require a simple protected DACL");
        let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
        let principal = sid_string((&ace.SidStart as *const u32).cast_mut().cast())?;
        if privileged(&principal) || private == Some(principal.as_str()) { continue; }
        let mask = if private.is_some() { u32::MAX }
            else if ancestor { WRITE & !CREATE_CHILD } else { WRITE };
        ensure!(ace.Mask & mask == 0,
            "filesystem ACL grants unauthorized {} access", if private.is_some() { "data" } else { "write" });
    }
    Ok(())
}

pub struct Guard { _handles: Vec<File> }

// Reject UNC, devices, ADS, reparse points and parent traversal rather than
// silently canonicalizing them into a different security boundary. Hold
// handles without FILE_SHARE_DELETE across the operation using the path.
fn verify(path: &Path, private_root: Option<(&Path, &str)>) -> Result<Guard> {
    let mut components = path.components();
    let prefix = match components.next() {
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => p.as_os_str(),
        _ => anyhow::bail!("service paths must be local absolute drive paths"),
    };
    ensure!(matches!(components.next(), Some(Component::RootDir)), "service path is not absolute");
    let mut current = PathBuf::from(prefix);
    current.push(r"\");
    let names = components.map(|component| match component {
        Component::Normal(name) if !name.to_string_lossy().contains(':')
            && !name.to_string_lossy().ends_with([' ', '.']) => Ok(name),
        _ => anyhow::bail!("service path contains traversal or unsupported name"),
    }).collect::<Result<Vec<_>>>()?;
    let mut handles = Vec::new();
    for index in 0..=names.len() {
        if index != 0 { current.push(names[index - 1]); }
        let file = OpenOptions::new().access_mode(READ_CONTROL_ATTRIBUTES)
            .share_mode(3).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&current).with_context(|| format!("inspect service path {}", current.display()))?;
        let meta = file.metadata()?;
        ensure!(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "reparse point is not allowed in service path {}", current.display());
        ensure!(index == names.len() || meta.is_dir(), "service ancestor is not a directory");
        // A protected executable is not safe if its containing directory
        // permits an untrusted principal to create adjacent DLLs/resources.
        // The ancestor creation exception is only for more distant directories.
        if private_root.is_none() && meta.is_file() && index == names.len() && index > 0 {
            verify_acl(handles.last().context("missing service file parent")?, false, None)
                .with_context(|| format!("untrusted containing directory for {}", current.display()))?;
        }
        let private = private_root.filter(|(root, _)| current.starts_with(root)).map(|(_, sid)| sid);
        verify_acl(&file, (index == 0 && !names.is_empty()) || index + 1 < names.len(), private)
            .with_context(|| format!("untrusted service path {}", current.display()))?;
        handles.push(file);
    }
    Ok(Guard { _handles: handles })
}

pub fn protected(path: &Path) -> Result<Guard> { verify(path, None) }
pub fn private(path: &Path, root: &Path, sid: &str) -> Result<Guard> {
    ensure!(path.starts_with(root), "service data path outside its protected directory");
    verify(path, Some((root, sid)))
}

pub fn root() -> Result<PathBuf> {
    let mut value = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut value) };
    ensure!(hr == 0 && !value.is_null(), "resolve Windows Program Files ({hr:#x})");
    let dir = PathBuf::from(unsafe { from_wide(value) });
    unsafe { CoTaskMemFree(value.cast()); }
    ensure!(dir.is_absolute(), "invalid Program Files known folder");
    Ok(dir.join("ProcessMonitor.Service"))
}
pub fn image() -> Result<PathBuf> { Ok(root()?.join("process-monitor.exe")) }
pub fn data() -> Result<PathBuf> { Ok(root()?.join("data")) }
pub fn config() -> Result<PathBuf> { Ok(data()?.join("config.toml")) }

fn descriptor(sddl: &str) -> Result<Local> {
    let mut sd = null_mut();
    let text = wide(OsStr::new(sddl));
    ensure!(unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut sd, null_mut()) } != 0,
        "create protected service security descriptor");
    Ok(Local(sd))
}
fn acl(sid: &str, data: bool, directory: bool) -> String {
    let flags = if directory { "OICI" } else { "" };
    let rights = if data { "0x1301bf" } else { "0x1200a9" };
    // The executable must be readable by the ordinary desktop operator for
    // native runas. Its private data directory grants no such access.
    let users = if data { String::new() } else { format!("(A;{flags};0x1200a9;;;BU)") };
    format!("O:BAG:BAD:P(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)(A;{flags};{rights};;;{sid}){users}")
}
fn attributes(sd: &Local) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0, bInheritHandle: 0 }
}

fn create_dir(path: &Path, sid: &str, data: bool) -> Result<bool> {
    let _parent = protected(path.parent().context("missing service directory parent")?)?;
    let sd = descriptor(&acl(sid, data, true))?;
    let attr = attributes(&sd);
    let name = wide(path.as_os_str());
    let created = unsafe { CreateDirectoryW(name.as_ptr(), &attr) } != 0;
    if !created {
        let e = std::io::Error::last_os_error();
        ensure!(e.raw_os_error() == Some(183), "create protected service directory: {e}");
    }
    let _guard = if data { private(path, path, sid)? } else { protected(path)? };
    ensure!(path.is_dir(), "service storage is not a directory");
    Ok(created)
}
fn write_new(path: &Path, bytes: &[u8], sid: &str, data: bool) -> Result<()> {
    let sd = descriptor(&acl(sid, data, false))?;
    let attr = attributes(&sd);
    let name = wide(path.as_os_str());
    let handle = unsafe { CreateFileW(name.as_ptr(), 0x4000_0000, 0, &attr,
        CREATE_NEW, FILE_ATTRIBUTE_NORMAL, null_mut()) };
    ensure!(!handle.is_null() && handle as isize != -1,
        "create protected service file: {}", std::io::Error::last_os_error());
    let mut file = unsafe { File::from_raw_handle(handle) };
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = result {
        let _ = fs::remove_file(path);
        return Err(e).context("write protected service file");
    }
    Ok(())
}
fn read_locked(path: &Path) -> Result<Vec<u8>> {
    let file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    ensure!(file.metadata()?.len() <= 64 * 1024 * 1024, "service input file exceeds 64 MiB");
    let mut bytes = Vec::new();
    file.take(64 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 64 * 1024 * 1024, "service input file exceeds 64 MiB");
    Ok(bytes)
}

// Check only a bounded set of known startup locations. The administrator
// remains responsible for the trusted installation and script's subsequent
// imports/child actions. This is not a recursive dependency scanner.
fn guard_existing(path: &Path, guards: &mut Vec<Guard>) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => { guards.push(protected(path)?); Ok(true) }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("inspect runtime startup path {}", path.display())),
    }
}

fn small_config(path: &Path, limit: u64) -> Result<String> {
    let file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "runtime startup configuration is too large");
    String::from_utf8(data).context("runtime startup configuration must be UTF-8")
}

fn venv_config(text: &str) -> Result<(PathBuf, bool)> {
    let mut home = None;
    let mut system_site = None;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() { continue; }
        let (key, value) = line.split_once('=').context("unsupported pyvenv.cfg syntax")?;
        let (key, value) = (key.trim(), value.trim());
        // Require conventional CPython spelling and unambiguous single values
        // across the native redirector and Python's startup config parser.
        ensure!(!value.contains(['\0', '\r']), "unsupported pyvenv.cfg value");
        match key {
            "home" => {
                ensure!(home.is_none() && !value.is_empty() && !value.contains('"'), "ambiguous Python base home");
                ensure!(raw_line == format!("home = {value}"), "unsupported Python home syntax");
                home = Some(PathBuf::from(value));
            }
            "include-system-site-packages" => {
                ensure!(system_site.is_none(), "ambiguous Python system-site-packages setting");
                system_site = Some(match value { "true" => true, "false" => false, _ => anyhow::bail!("unsupported Python system-site-packages setting") });
            }
            "version" | "executable" | "command" => {},
            _ => anyhow::bail!("unsupported pyvenv.cfg setting"),
        }
    }
    let home = home.context("pyvenv.cfg does not identify a base installation")?;
    ensure!(home.is_absolute(), "Python base installation must be an absolute path");
    Ok((home, system_site.context("pyvenv.cfg lacks system-site-packages setting")?))
}

fn site_root(root: &Path, guards: &mut Vec<Guard>) -> Result<()> {
    if !guard_existing(root, guards)? { return Ok(()); }
    ensure!(root.is_dir(), "Python site-packages is not a directory");
    // .pth executable lines can run arbitrary startup code before the entry
    // point; support path-only files, not editable installs/startup hooks.
    for (count, entry) in fs::read_dir(root)?.enumerate() {
        ensure!(count < 4096, "Python site-packages exceeds the supported startup inventory");
        let entry = entry?;
        let path = entry.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pth")) { continue; }
        guards.push(protected(&path)?);
        ensure!(path.is_file(), "Python .pth entry is not a file");
        let content = small_config(&path, 64 * 1024)?;
        for line in content.lines() {
            if line.trim().is_empty() || line.starts_with('#') { continue; }
            ensure!(line == line.trim() && line.is_ascii(), "unsupported Python .pth path encoding or whitespace");
            ensure!(!line.starts_with("import ") && !line.starts_with("import\t"),
                "protected Python does not support executable .pth startup hooks; use a trusted environment without them");
            let path = Path::new(line);
            ensure!(!line.contains('\0') && !path.components().any(|c| matches!(c, Component::ParentDir)),
                "unsupported Python .pth path");
            let resolved = if path.is_absolute() { path.to_owned() } else {
                ensure!(!path.has_root() && !path.components().any(|c| matches!(c, Component::Prefix(_))), "unsupported Python .pth path");
                root.join(path)
            };
            // Only already trusted site roots can be extended, not arbitrary
            // absolute paths or links into another installation.
            ensure!(resolved.starts_with(root), "protected Python .pth paths must stay inside site-packages");
            guards.push(protected(&resolved).context("untrusted Python .pth search path")?);
            if resolved.is_dir() {
                for name in ["sitecustomize.py", "sitecustomize.pyc", "sitecustomize"] {
                    guard_existing(&resolved.join(name), guards)?;
                }
            }
        }
    }
    for name in ["sitecustomize.py", "sitecustomize.pyc", "sitecustomize"] {
        guard_existing(&root.join(name), guards)?;
    }
    Ok(())
}

fn python_runtime(executable: &Path, guards: &mut Vec<Guard>, context: AdmissionContext) -> Result<()> {
    ensure!(executable.file_name().is_some_and(|n| n.eq_ignore_ascii_case("python.exe")),
        "protected Python requires the concrete CPython python.exe");
    // CPython's Windows venv launcher uses this variable before isolated
    // startup. Never accept a foreign inherited redirector context.
    if context == AdmissionContext::CurrentService {
        ensure!(std::env::var_os("__PYVENV_LAUNCHER__").is_none() && std::env::var_os("PYTHONEXECUTABLE").is_none(),
            "unexpected inherited Python launcher environment");
    }
    let runtime = executable.parent().context("missing Python interpreter directory")?;
    let parent = runtime.parent().context("missing Python parent directory")?;
    let adjacent = runtime.join("pyvenv.cfg");
    let above = parent.join("pyvenv.cfg");
    let adjacent_exists = guard_existing(&adjacent, guards)?;
    let above_exists = guard_existing(&above, guards)?;
    ensure!(!(adjacent_exists && above_exists), "ambiguous Python virtual environment configuration");
    let (base, venv) = if adjacent_exists || above_exists {
        ensure!(above_exists && runtime.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Scripts")),
            "protected Python requires a standard Scripts/python.exe virtual environment");
        guards.push(protected(parent)?);
        let (base, system_site) = venv_config(&small_config(&above, 4095)?)?;
        guards.push(protected(&base).context("untrusted Python base installation")?);
        guards.push(protected(&base.join("python.exe")).context("untrusted Python base interpreter")?);
        ensure!(!base.join("pyvenv.cfg").try_exists()? &&
            !base.parent().context("missing Python base parent")?.join("pyvenv.cfg").try_exists()?,
            "nested or ambiguous Python base environment");
        (base, Some((parent.to_owned(), system_site)))
    } else { (runtime.to_owned(), None) };
    // Standard installed CPython only. Its isolated startup skips registry
    // and user/environment path injection. Alternate ._pth layouts and
    // source/build installations require a separate evidenced contract.
    let lib = base.join("Lib");
    for path in [lib.clone(), lib.join("os.py"), lib.join("site.py"), lib.join("encodings")] {
        guards.push(protected(&path).context("protected Python requires a standard trusted CPython library layout")?);
    }
    for path in [base.as_path(), runtime] {
        for (count, entry) in fs::read_dir(path)?.enumerate() {
            ensure!(count < 1024, "unsupported Python runtime directory inventory");
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            ensure!(!name.ends_with("._pth") && name != "pybuilddir.txt",
                "protected Python does not support alternate ._pth or source-build layouts");
            if name.ends_with(".dll") || name.ends_with(".zip") || name.ends_with(".pyd") {
                guards.push(protected(&entry.path()).context("untrusted Python startup library")?);
            }
        }
    }
    let dlls = base.join("DLLs");
    if guard_existing(&dlls, guards)? {
        ensure!(dlls.is_dir(), "Python DLLs is not a directory");
        for (count, entry) in fs::read_dir(&dlls)?.enumerate() {
            ensure!(count < 1024, "unsupported Python DLL inventory");
            let entry = entry?;
            if entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("pyd")) {
                guards.push(protected(&entry.path()).context("untrusted Python runtime extension")?);
            }
        }
    }
    for dir in [&base, &lib] {
        for name in ["sitecustomize.py", "sitecustomize.pyc", "sitecustomize"] {
            guard_existing(&dir.join(name), guards)?;
        }
    }
    if let Some((venv, system_site)) = venv {
        guards.push(protected(&venv.join("Lib"))?);
        // Windows site.py processes both the prefix and Lib/site-packages.
        site_root(&venv, guards)?;
        site_root(&venv.join("Lib").join("site-packages"), guards)?;
        if system_site { site_root(&base, guards)?; site_root(&lib.join("site-packages"), guards)?; }
    } else {
        site_root(&base, guards)?;
        site_root(&lib.join("site-packages"), guards)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AdmissionContext {
    // Provisioning runs under the elevated operator, not the SCM principal.
    // Check installation-wide trust now and account-dependent trust in SCM.
    Import,
    CurrentService,
}

// PowerShell's own distribution contains this JSON file. Its presence is
// not a trust failure. Check only the supported startup contract, never
// interpret or change execution policy or emulate the engine's settings.
// https://learn.microsoft.com/powershell/module/microsoft.powershell.core/about/about_powershell_config
fn validate_powershell_config(text: &str) -> Result<()> {
    let json: serde_json::Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
        .context("invalid PowerShell startup JSON")?;
    let object = json.as_object().context("PowerShell startup configuration must be a JSON object")?;
    for (name, value) in object {
        match name.to_ascii_lowercase().as_str() {
            "microsoft.powershell:executionpolicy"
            | "disableimplicitwincompat"
            | "windowspowershellcompatibilitymoduledenylist"
            | "windowspowershellcompatibilitynoclobbermodulelist"
            | "logchannels" | "logidentity" | "logkeywords" | "loglevel" => {},
            "psmodulepath" => anyhow::bail!("protected PowerShell does not support PSModulePath overrides in startup JSON; use trusted default module locations"),
            "experimentalfeatures" => ensure!(value.as_array().is_some_and(|v| v.is_empty()),
                "protected PowerShell does not support experimental startup features"),
            "powershellpolicies" => {
                let policies = value.as_object().context("invalid PowerShellPolicies object")?;
                for policy in policies.keys() {
                    match policy.to_ascii_lowercase().as_str() {
                        "executionpolicy" | "scriptexecution" | "modulelogging" | "protectedeventlogging"
                        | "scriptblocklogging" | "transcription" | "updatablehelp" => {},
                        _ => anyhow::bail!("unsupported PowerShell startup policy: {policy}"),
                    }
                }
            }
            _ => anyhow::bail!("unsupported PowerShell startup setting: {name}"),
        }
    }
    Ok(())
}

fn powershell_config(path: &Path, guards: &mut Vec<Guard>) -> Result<()> {
    if guard_existing(path, guards)? {
        let content = small_config(path, 64 * 1024)?;
        validate_powershell_config(&content)
            .with_context(|| format!("unsupported PowerShell startup configuration at {}", path.display()))?;
    }
    Ok(())
}

fn powershell_runtime(executable: &Path, guards: &mut Vec<Guard>, context: AdmissionContext) -> Result<()> {
    let runtime = executable.parent().context("missing PowerShell interpreter directory")?;
    let core = executable.file_name().is_some_and(|n| n.eq_ignore_ascii_case("pwsh.exe"));
    let product = if core { "PowerShell" } else { "WindowsPowerShell" };
    // These are the default startup roots for the selected engine, not a
    // recursive module inventory or a trust requirement for other engines.
    let modules = runtime.join("Modules");
    guards.push(protected(&modules).context("protected PowerShell Modules directory required")?);
    ensure!(modules.is_dir(), "PowerShell Modules is not a directory");
    let program_files = root()?.parent().context("missing Program Files directory")?.to_owned();
    guard_existing(&program_files.join(product).join("Modules"), guards)
        .context("untrusted machine PowerShell module directory")?;
    if core {
        // Accept the installed, ACL-guarded distribution configuration.
        // Reject overrides that invalidate the verified startup roots.
        powershell_config(&runtime.join("powershell.config.json"), guards)?;
    }
    for name in if core { &["pwsh.exe.config", "pwsh.dll", "System.Management.Automation.dll"][..] }
        else { &["powershell.exe.config"][..] } {
        guard_existing(&runtime.join(name), guards)?;
    }
    if context == AdmissionContext::CurrentService {
        // At portal admission and at launch this is the actual SCM account.
        // Never inspect the elevated installer's Documents as if it were the
        // future service user's startup environment.
        let mut value = null_mut();
        let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Documents, 0x4000, null_mut(), &mut value) }; // KF_FLAG_DONT_VERIFY
        ensure!(hr == 0 && !value.is_null(), "cannot verify PowerShell current-account module location ({hr:#x})");
        let docs = PathBuf::from(unsafe { from_wide(value) });
        unsafe { CoTaskMemFree(value.cast()); }
        ensure!(docs.is_absolute() && matches!(docs.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))),
            "PowerShell module location must be on a local drive");
        guard_existing(&docs.join(product).join("Modules"), guards)
            .context("untrusted current-account PowerShell module directory")?;
        if core {
            powershell_config(&docs.join(product).join("powershell.config.json"), guards)?;
        }
    }
    Ok(())
}

pub fn workload(p: &crate::launch::ResolvedLaunch) -> Result<Vec<Guard>> {
    workload_with_context(p, AdmissionContext::CurrentService)
}

fn workload_with_context(p: &crate::launch::ResolvedLaunch, context: AdmissionContext) -> Result<Vec<Guard>> {
    // The resolver rejects operator environment overrides in protected
    // mode. Only its explicit script startup environment may be nonempty.
    ensure!(p.protected_script || p.env.is_empty(), "unexpected protected launch environment");
    // Keep path identities pinned through native process creation at the
    // launch call site rather than releasing all handles before CreateProcessW.
    let mut guards = vec![protected(&p.target)?, protected(&p.cwd)?];
    if p.executable != p.target { guards.push(protected(&p.executable).context("untrusted service runtime executable")?); }
    // Never executed, but opened for identity: same local protected path
    // rules (no UNC, reparse or traversal) before any identity query.
    if let Some(child) = &p.child { guards.push(protected(&child.executable).context("untrusted service child process path")?); }
    ensure!(p.target.is_file() && p.executable.is_file() && p.cwd.is_dir(), "service application, runtime or working directory is unavailable");
    use crate::launch::TargetKind;
    if matches!(p.kind, TargetKind::Python | TargetKind::PowerShell) {
        ensure!(p.protected_script, "protected script launch must use the protected resolver");
        guards.push(protected(p.target.parent().context("missing script directory")?)?);
        let runtime = p.executable.parent().context("missing runtime directory")?;
        guards.push(protected(runtime)?);
        if p.kind == TargetKind::Python {
            python_runtime(&p.executable, &mut guards, context)?;
        } else {
            powershell_runtime(&p.executable, &mut guards, context)?;
        }
    }
    // Command arguments can carry application-specific script/configuration
    // references; reject explicit untrusted absolute paths. Other argument
    // semantics are an operator trust decision, not a generic shell parser.
    for arg in &p.args {
        let value = arg.split_once('=').map_or(arg.as_str(), |(_, value)| value);
        let path = Path::new(value.trim_matches('"'));
        if path.is_absolute() {
            guards.push(protected(path).context("untrusted absolute service argument path")?);
        } else {
            ensure!(!path.has_root() && !path.components().any(|c| matches!(c, Component::Prefix(_) | Component::ParentDir)),
                "service argument contains a drive-relative, rooted or parent-traversal path");
            // Resolve existing relative resources in the already protected cwd.
            // Unknown argument syntax remains an explicit operator responsibility.
            let relative = p.cwd.join(path);
            if relative.try_exists()? {
                guards.push(protected(&relative).context("untrusted relative service argument path")?);
            }
        }
    }
    Ok(guards)
}

pub fn prepare(source: &Path, source_config: Option<&Path>, sid: &str) -> Result<()> {
    let _source_guard = protected(source).context("Place the trusted EXE in an administrator-protected folder before service setup")?;
    let binary = read_locked(source)?;
    ensure!(binary.starts_with(b"MZ"), "source is not a Windows executable");
    let imported = if let Some(path) = source_config {
        let _guard = protected(path).context("service configuration import must be administrator-protected")?;
        let text = String::from_utf8(read_locked(path)?)?;
        let mut candidate = crate::config::Config::parse(&text)?;
        candidate.token = crate::config::random_token()?;
        candidate.validate_service_port()?;
        for entry in &candidate.process {
            let resolved = crate::launch::resolve(entry, true)?;
            workload_with_context(&resolved, AdmissionContext::Import)
                .with_context(|| format!("service application {} rejected during import", entry.id))?;
        }
        Some(candidate)
    } else { None };
    let root = root()?;
    create_dir(&root, sid, false)?;
    let _root_guard = protected(&root)?;
    let image = image()?;
    if !image.try_exists()? { write_new(&image, &binary, sid, false)?; }
    let _image_guard = protected(&image)?;
    ensure!(read_locked(&image)? == binary,
        "A different protected service executable exists. No replacement was performed; update it explicitly as administrator with the service stopped.");
    let data = data()?;
    create_dir(&data, sid, true)?;
    let _data_guard = private(&data, &data, sid)?;
    let config = config()?;
    if !config.try_exists()? {
        let candidate = match imported {
            Some(candidate) => candidate,
            None => {
                let mut candidate = crate::config::Config::initial()?;
                candidate.port = 8787;
                candidate
            }
        };
        candidate.validate_service_port()?;
        for entry in &candidate.process {
            let resolved = crate::launch::resolve(entry, true)?;
            workload_with_context(&resolved, AdmissionContext::Import)
                .with_context(|| format!("service application {} rejected during import", entry.id))?;
        }
        let bytes = toml::to_string_pretty(&candidate)?;
        write_new(&config, bytes.as_bytes(), sid, true)?;
    } else {
        ensure!(source_config.is_none(), "retained service configuration exists; use it explicitly instead of overwriting it");
    }
    let _config_guard = private(&config, &data, sid)?;
    let candidate = crate::config::Config::load(&config)?;
    candidate.validate_service_port()?;
    // Retained entries may need repair. Validate their trust at actual launch.
    Ok(())
}

pub fn verify_runtime(path: &Path, sid: &str) -> Result<()> {
    ensure!(path == config()? && std::env::current_exe()? == image()?,
        "service image/configuration do not match the protected installation");
    let _image = protected(&image()?)?;
    let _data = private(&data()?, &data()?, sid)?;
    let _config = private(path, &data()?, sid)?;
    Ok(())
}

// The native integration test stages the exact release bytes in a protected
// operator folder; the production installation still provisions its own root.
#[cfg(test)]
pub(crate) fn stage_test_file(path: &Path, bytes: &[u8]) -> Result<()> {
    write_new(path, bytes, LOCAL_SERVICE, false)
}

#[cfg(test)]
pub(crate) fn stage_test_image(dir: &Path, bytes: &[u8]) -> Result<PathBuf> {
    ensure!(create_dir(dir, LOCAL_SERVICE, false)?, "test staging already exists");
    let image = dir.join("process-monitor.exe");
    write_new(&image, bytes, LOCAL_SERVICE, false)?;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn powershell_startup_accepts_distribution_and_preserves_policy() {
        // Upstream v7.6.10 build.psm1 publishes these settings on Windows.
        let distribution = r#"{
            "Microsoft.PowerShell:ExecutionPolicy": "RemoteSigned",
            "WindowsPowerShellCompatibilityModuleDenyList": ["PSScheduledJob", "BestPractices", "UpdateServices"]
        }"#;
        assert!(validate_powershell_config(distribution).is_ok());
        assert!(validate_powershell_config(&format!("\u{feff}{distribution}")).is_ok());
        assert!(validate_powershell_config(r#"{"Microsoft.PowerShell:ExecutionPolicy":"AllSigned","PowerShellPolicies":{"ScriptExecution":{"ExecutionPolicy":"Restricted"}}}"#).is_ok());
        for invalid in [
            r#"{"PSModulePath":"C:\\untrusted"}"#,
            r#"{"psmodulepath":"%USERPROFILE%\\Modules"}"#,
            r#"{"PSModule\u0050ath":""}"#,
            r#"{"PowerShellPolicies":{"ConsoleSessionConfiguration":{"EnableConsoleSessionConfiguration":true}}}"#,
            r#"{"ExperimentalFeatures":["PSSubsystemPluginModel"]}"#,
            r#"{"FutureStartupRedirect":"C:\\untrusted"}"#,
            r#"[]"#,
            r#"{"#,
        ] {
            assert!(validate_powershell_config(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn venv_config_requires_unambiguous_absolute_home() {
        let (home, system) = venv_config("home = C:\\Python312\ninclude-system-site-packages = false\nversion = 3.12.10\n").unwrap();
        assert_eq!(home, PathBuf::from(r"C:\Python312"));
        assert!(!system);
        for invalid in ["home = relative\ninclude-system-site-packages = false",
            "home = C:\\Python\nhome = C:\\Other\ninclude-system-site-packages = false",
            "home = C:\\Python\ninclude-system-site-packages = maybe",
            "home = C:\\Python\ninclude-system-site-packages = false\nunknown = 1"] {
            assert!(venv_config(invalid).is_err());
        }
    }

    #[test]
    fn rejects_relative_unc_and_traversal_service_paths() {
        for p in [r"relative.exe", r"\\server\share\tool.exe", r"C:\Windows\..\tool.exe",
            r"C:\Windows\tool.exe:stream", r"C:\Windows\bad."] {
            assert!(protected(Path::new(p)).is_err(), "{p}");
        }
    }
}
