//! Canonical workload launch classification and command construction.
//! Native process creation and lifecycle ownership remain in job/manager.
use crate::config::ProcessConfig;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, path::{Path, PathBuf}};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetKind { Exe, Batch, PowerShell, Python }

impl TargetKind {
    pub(crate) fn classify(path: &Path) -> Option<Self> {
        let ext = path.extension()?;
        if ext.eq_ignore_ascii_case("exe") { Some(Self::Exe) }
        else if ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd") { Some(Self::Batch) }
        else if ext.eq_ignore_ascii_case("ps1") { Some(Self::PowerShell) }
        else if ext.eq_ignore_ascii_case("py") { Some(Self::Python) }
        else { None }
    }

    fn accepts_runtime(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false; };
        path.is_absolute() && !path.to_string_lossy().contains('\0')
            && !path.components().any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps"))
            && match self {
                Self::PowerShell => ["powershell.exe", "pwsh.exe"].iter().any(|n| name.eq_ignore_ascii_case(n)),
                Self::Python => name.eq_ignore_ascii_case("python.exe") || name.eq_ignore_ascii_case("python3.exe"),
                _ => false,
            }
    }
}

pub(crate) const MAX_CHILD_ARGS: usize = 32;

/// Borrowed command shared by managed applications and their actions, so
/// both pass the same path, target-kind and runtime rules.
#[derive(Clone, Copy)]
pub(crate) struct CommandSpec<'a> {
    pub(crate) id: &'a str,
    pub(crate) program: &'a Path,
    pub(crate) runtime: Option<&'a Path>,
    pub(crate) cwd: &'a Path,
    pub(crate) args: &'a [String],
}

pub(crate) fn validate_command(c: &CommandSpec) -> Result<TargetKind> {
    ensure!(c.program.is_absolute() && c.cwd.is_absolute(), "{}: absolute program and cwd required", c.id);
    ensure!(!c.program.to_string_lossy().contains('\0') && !c.cwd.to_string_lossy().contains('\0') && c.args.iter().all(|a| !a.contains('\0')), "{}: NUL in command", c.id);
    let kind = TargetKind::classify(c.program)
        .with_context(|| format!("{}: use EXE, BAT, CMD, PS1 or PY", c.id))?;
    if kind == TargetKind::Batch {
        ensure!(c.args.is_empty(), "{}: batch arguments not supported; use a wrapper script", c.id);
        ensure!(!c.program.to_string_lossy().chars().any(|c| "%!&|<>^\"\r\n".contains(c)), "{}: unsafe batch path", c.id);
    }
    match kind {
        TargetKind::PowerShell | TargetKind::Python => {
            let runtime = c.runtime.context("Select a concrete interpreter executable for this script")?;
            ensure!(kind.accepts_runtime(runtime), "Select an absolute interpreter path (powershell.exe/pwsh.exe or python.exe/python3.exe); aliases and launchers are not supported");
        }
        _ => ensure!(c.runtime.is_none(), "Interpreter selection is only valid for PS1 and PY scripts"),
    }
    Ok(kind)
}

pub(crate) fn validate(p: &ProcessConfig) -> Result<TargetKind> {
    let kind = validate_command(&p.command())?;
    crate::environment::validate(&p.env).with_context(|| format!("{}: invalid environment overrides", p.id))?;
    if let Some(child) = &p.child {
        // Identity evidence only: a local absolute EXE, never executed and
        // never resolved through PATH. Remote files are not opened.
        let local = matches!(child.executable.components().next(), Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)));
        ensure!(local && child.executable.is_absolute()
            && child.executable.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && !child.executable.to_string_lossy().contains('\0'),
            "{}: child process must be an absolute local EXE path", p.id);
        ensure!(child.args.len() <= MAX_CHILD_ARGS && child.args.iter().all(|a| !a.is_empty() && !a.contains('\0')),
            "{}: child process arguments must be nonempty (at most {MAX_CHILD_ARGS})", p.id);
    }
    Ok(kind)
}

/// Fully constructed native command for a single generation. Only the
/// supervisor's job owner may execute this request.
#[derive(Clone)]
pub(crate) struct ResolvedLaunch {
    pub(crate) kind: TargetKind,
    pub(crate) target: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) executable: PathBuf,
    pub(crate) command_line: String,
    pub(crate) cwd: PathBuf,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) protected_script: bool,
    pub(crate) allow_multiple_instances: bool,
    pub(crate) child: Option<crate::config::ChildIdentity>,
    /// Managed (parent) application; owns the terminal-history identity.
    pub(crate) id: String,
    pub(crate) name: String,
    /// Configured action (ID, name) for a one-shot action run; None for the
    /// managed application itself.
    pub(crate) action: Option<(String, String)>,
}

// Standard Windows CRT argument quoting, including trailing backslashes.
pub(crate) fn quote(s: &str) -> String {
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

/// Admission is a workload concern, never a supervisor integrity check.
pub(crate) fn admit(p: &ResolvedLaunch, service: bool) -> Result<Vec<crate::service_security::Guard>> {
    // Protected mode must reject UNC, reparse and unsafe paths BEFORE any
    // ordinary filesystem availability query against user-provided paths.
    if service { return crate::service_security::workload(p); }
    let name = p.action.as_ref().map_or(&p.name, |(_, name)| name);
    ensure!(p.target.is_file(), "{name}: application file not found or inaccessible");
    ensure!(p.executable.is_file(), "{name}: runtime executable not found or inaccessible");
    ensure!(p.cwd.is_dir(), "{name}: working directory not found or inaccessible");
    Ok(Vec::new())
}

pub(crate) fn system_directory() -> Result<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    ensure!(len > 0 && len < buf.len(), "cannot resolve Windows system directory");
    Ok(PathBuf::from(String::from_utf16(&buf[..len])?))
}

/// Native executable and command line for a validated command. `protected`
/// selects isolated interpreter startup for service-mode scripts.
pub(crate) fn command_line(c: &CommandSpec, kind: TargetKind, protected: bool) -> Result<(PathBuf, String)> {
    let path = c.program.to_str().context("non-Unicode program path")?;
    Ok(match kind {
        TargetKind::Exe => {
            let mut cmd = quote(path);
            for arg in c.args { cmd.push(' '); cmd.push_str(&quote(arg)); }
            (c.program.to_path_buf(), cmd)
        }
        TargetKind::Batch => {
            // Never resolve cmd.exe through PATH or a user-controlled COMSPEC.
            let exe = system_directory()?.join("cmd.exe");
            let cmd = format!("{} /D /V:OFF /S /C \"\"{}\"\"", quote(exe.to_str().context("system path")?), path);
            (exe, cmd)
        }
        TargetKind::PowerShell | TargetKind::Python => {
            let exe = c.runtime.context("Select a concrete script runtime")?.to_path_buf();
            let mut cmd = quote(exe.to_str().context("non-Unicode interpreter path")?);
            if kind == TargetKind::PowerShell {
                cmd.push_str(" -NoProfile -NonInteractive -File ");
            } else if protected {
                // CPython isolated mode excludes user site, PYTHON* and
                // registry search paths, and does not prepend the script dir.
                cmd.push_str(" -I ");
            } else {
                cmd.push(' ');
            }
            cmd.push_str(&quote(path));
            for arg in c.args { cmd.push(' '); cmd.push_str(&quote(arg)); }
            (exe, cmd)
        }
    })
}

pub(crate) fn resolve(p: &ProcessConfig, service: bool) -> Result<ResolvedLaunch> {
    let kind = validate(p)?;
    ensure!(!service || p.env.is_empty(), "environment overrides are supported only in desktop/foreground mode");
    let protected_script = service && matches!(kind, TargetKind::PowerShell | TargetKind::Python);
    let (executable, command_line) = command_line(&p.command(), kind, protected_script)?;
    let env = if protected_script {
        // The default SCM PATH can contain third-party writable directories.
        // Do not feed them into interpreter DLL or module startup discovery.
        let system = system_directory()?;
        let mut env = BTreeMap::from([("PATH".into(), system.to_str().context("non-Unicode system directory")?.to_owned())]);
        if kind == TargetKind::PowerShell {
            let modules = executable.parent().context("missing interpreter directory")?.join("Modules");
            env.insert("PSModulePath".into(), modules.to_str().context("non-Unicode module directory")?.to_owned());
        }
        env
    } else { p.env.clone() };
    Ok(ResolvedLaunch { kind, target: p.program.clone(), args: p.args.clone(), executable, command_line, cwd: p.cwd.clone(), env, protected_script,
        allow_multiple_instances: p.allow_multiple_instances, child: p.child.clone(), id: p.id.clone(), name: p.name.clone(), action: None })
}

/// One configured action of `app`, built through the same command rules and
/// construction as the application. Actions are desktop/foreground only,
/// have no environment overrides and no instance identity.
pub(crate) fn resolve_action(app: &ProcessConfig, action: &crate::config::ActionConfig, service: bool) -> Result<ResolvedLaunch> {
    ensure!(!service, "Application actions are available only in desktop or foreground mode");
    let spec = action.command();
    let kind = validate_command(&spec)?;
    let (executable, command_line) = command_line(&spec, kind, false)?;
    Ok(ResolvedLaunch { kind, target: action.program.clone(), args: action.args.clone(), executable, command_line, cwd: action.cwd.clone(),
        env: BTreeMap::new(), protected_script: false, allow_multiple_instances: true, child: None, id: app.id.clone(), name: app.name.clone(),
        action: Some((action.id.clone(), action.name.clone())) })
}

/// Suggestions are advisory and are evaluated only on an explicit editor
/// request. Never execute candidates, resolve PATH, or persist a suggestion.
pub(crate) fn runtime_candidates(target: &Path) -> Result<Vec<PathBuf>> {
    let kind = TargetKind::classify(target).context("Unsupported application type")?;
    ensure!(matches!(kind, TargetKind::PowerShell | TargetKind::Python), "Runtime discovery is only available for scripts");
    ensure!(target.is_absolute() && !target.to_string_lossy().contains('\0'), "Select an absolute script path first");
    let mut candidates = Vec::new();
    if kind == TargetKind::PowerShell {
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            candidates.push(PathBuf::from(program_files).join(r"PowerShell\7\pwsh.exe"));
        }
        candidates.push(system_directory()?.join(r"WindowsPowerShell\v1.0\powershell.exe"));
    } else {
        // A small bounded search of conventional project layouts, not a scan.
        for parent in target.parent().into_iter().flat_map(|p| p.ancestors()).take(3) {
            for suffix in [r".venv\Scripts\python.exe", r"venv\Scripts\python.exe", r"python_embeded\python.exe", r"python_embedded\python.exe", r"python\python.exe", "python.exe"] {
                candidates.push(parent.join(suffix));
            }
        }
        candidates.extend(registered_python());
    }
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|p| kind.accepts_runtime(p) && matches!(p.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
        && p.is_file() && seen.insert(p.to_string_lossy().to_lowercase()));
    Ok(candidates)
}

fn registered_python() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::*;
    use std::ptr::{null, null_mut};
    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
    struct Key(HKEY);
    impl Drop for Key { fn drop(&mut self) { unsafe { RegCloseKey(self.0); } } }
    fn open(root: HKEY, path: &str, access: u32) -> Option<Key> {
        let mut key = null_mut();
        (unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ | access, &mut key) } == 0).then(|| Key(key))
    }
    fn subkeys(key: HKEY, limit: u32) -> Vec<String> {
        let mut keys = Vec::new();
        for index in 0..limit {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let status = unsafe { RegEnumKeyExW(key, index, name.as_mut_ptr(), &mut len, null_mut(), null_mut(), null_mut(), null_mut()) };
            if status == 259 { break; }
            if status == 0 {
                if let Ok(s) = String::from_utf16(&name[..len as usize]) { keys.push(s); }
            }
        }
        keys
    }
    fn value(key: HKEY, name: Option<&str>) -> Option<PathBuf> {
        let name = name.map(wide);
        let mut buffer = vec![0u16; 32768];
        let mut bytes = (buffer.len() * 2) as u32;
        let status = unsafe { RegGetValueW(key, null(), name.as_ref().map_or(null(), |n| n.as_ptr()),
            RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr().cast(), &mut bytes) };
        if status != 0 { return None; }
        let end = buffer.iter().position(|&n| n == 0)?;
        Some(PathBuf::from(String::from_utf16(&buffer[..end]).ok()?))
    }
    let mut result = Vec::new();
    // PEP 514: both user and machine registrations, including 32-bit view.
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Some(python) = open(root, r"Software\Python", view) else { continue; };
            for company in subkeys(python.0, 16) {
                let Some(company_key) = open(python.0, &company, view) else { continue; };
                for tag in subkeys(company_key.0, 32) {
                    let Some(install) = open(company_key.0, &format!(r"{tag}\InstallPath"), view) else { continue; };
                    if let Some(exe) = value(install.0, Some("ExecutablePath")).or_else(|| value(install.0, None).map(|p| p.join("python.exe"))) {
                        if result.len() < 128 { result.push(exe); }
                    }
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(program: &str, args: Vec<String>) -> ProcessConfig {
        ProcessConfig { id: "resolver".into(), name: "Resolver".into(), program: program.into(),
            runtime: None, cwd: r"C:\Program Files".into(), args, autostart: false, restart_policy: crate::config::RestartPolicy::Never, allow_multiple_instances: false, env: Default::default(), child: None, action: Vec::new(), web_url: None }
    }

    #[test]
    fn native_executable_keeps_argument_boundaries() {
        let p = entry(r"C:\Program Files\Example.EXE", vec!["".into(), r"C:\a b\".into(), "a\"b".into()]);
        let r = resolve(&p, false).unwrap();
        assert_eq!(r.executable, p.program);
        assert_eq!(r.command_line, r#""C:\Program Files\Example.EXE" "" "C:\a b\\" "a\"b""#);
        assert_eq!(r.cwd, p.cwd);
    }

    #[test]
    fn direct_script_uses_selected_interpreter_without_shell() {
        let mut p = entry(r"C:\project\run.ps1", vec!["".into(), "a\"b".into()]);
        assert!(resolve(&p, false).is_err());
        p.runtime = Some(r"C:\Program Files\PowerShell\7\pwsh.exe".into());
        let r = resolve(&p, false).unwrap();
        assert_eq!(r.command_line, r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -NonInteractive -File "C:\project\run.ps1" "" "a\"b""#);
        p.program = r"C:\project\run.py".into();
        assert!(resolve(&p, false).is_err());
        p.runtime = Some(r"C:\project\.venv\Scripts\python.exe".into());
        assert_eq!(resolve(&p, false).unwrap().command_line, r#""C:\project\.venv\Scripts\python.exe" "C:\project\run.py" "" "a\"b""#);
        assert_eq!(resolve(&p, true).unwrap().command_line, r#""C:\project\.venv\Scripts\python.exe" -I "C:\project\run.py" "" "a\"b""#);
        p.runtime = Some(r"C:\Windows\py.exe".into());
        assert!(resolve(&p, false).is_err());
        p.runtime = Some(r"C:\Users\user\AppData\Local\Microsoft\WindowsApps\python.exe".into());
        assert!(resolve(&p, false).is_err());
    }

    #[test]
    fn batch_uses_system_interpreter_and_original_path() {
        let p = entry(r"C:\Program Files\original.CmD", vec![]);
        let r = resolve(&p, false).unwrap();
        assert!(r.executable.is_absolute());
        assert_eq!(r.executable.file_name().unwrap(), "cmd.exe");
        assert_eq!(r.command_line, format!(r#"{} /D /V:OFF /S /C ""C:\Program Files\original.CmD"""#, quote(r.executable.to_str().unwrap())));
        assert!(resolve(&entry(r"C:\a&b.cmd", vec![]), false).is_err());
        assert!(resolve(&entry(r"C:\a.bat", vec!["arg".into()]), false).is_err());
        assert!(resolve(&entry(r"C:\a.txt", vec![]), false).is_err());
    }

    #[test]
    fn action_commands_share_process_rules_and_construction() {
        fn spec<'a>(program: &'a str, runtime: Option<&'a str>, args: &'a [String]) -> CommandSpec<'a> {
            CommandSpec { id: "action", program: Path::new(program), runtime: runtime.map(Path::new), cwd: Path::new(r"C:\Program Files"), args }
        }
        let args = vec!["a b".to_string(), "".into()];
        let exe = spec(r"C:\Program Files\Example.exe", None, &args);
        let kind = validate_command(&exe).unwrap();
        let r = resolve(&entry(r"C:\Program Files\Example.exe", args.clone()), false).unwrap();
        assert_eq!(command_line(&exe, kind, false).unwrap(), (r.executable, r.command_line));
        assert_eq!(validate_command(&spec(r"C:\a.bat", None, &args)).unwrap_err().to_string(), "action: batch arguments not supported; use a wrapper script");
        assert_eq!(validate_command(&spec(r"C:\a.bat", None, &[])).unwrap(), TargetKind::Batch);
        assert!(validate_command(&spec(r"C:\a.ps1", None, &[])).is_err());
        assert_eq!(validate_command(&spec(r"C:\a.ps1", Some(r"C:\Program Files\PowerShell\7\pwsh.exe"), &[])).unwrap(), TargetKind::PowerShell);
        assert!(validate_command(&spec(r"C:\a.exe", Some(r"C:\Python312\python.exe"), &[])).is_err());
        assert!(validate_command(&spec("a.exe", None, &[])).is_err());
    }
}
