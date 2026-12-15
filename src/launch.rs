//! Canonical workload launch classification and command construction.
//! Native process creation and lifecycle ownership remain in job/manager.
use crate::config::ProcessConfig;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, path::{Path, PathBuf}};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetKind { Exe, Batch }

impl TargetKind {
    pub(crate) fn classify(path: &Path) -> Option<Self> {
        let ext = path.extension()?;
        if ext.eq_ignore_ascii_case("exe") { Some(Self::Exe) }
        else if ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd") { Some(Self::Batch) }
        else { None }
    }
}

pub(crate) fn validate(p: &ProcessConfig) -> Result<TargetKind> {
    ensure!(p.program.is_absolute() && p.cwd.is_absolute(), "{}: absolute program and cwd required", p.id);
    ensure!(!p.program.to_string_lossy().contains('\0') && !p.cwd.to_string_lossy().contains('\0') && p.args.iter().all(|a| !a.contains('\0')), "{}: NUL in command", p.id);
    crate::environment::validate(&p.env).with_context(|| format!("{}: invalid environment overrides", p.id))?;
    let kind = TargetKind::classify(&p.program)
        .with_context(|| format!("{}: use EXE, BAT or CMD", p.id))?;
    if kind == TargetKind::Batch {
        ensure!(p.args.is_empty(), "{}: batch arguments not supported; use a wrapper script", p.id);
        ensure!(!p.program.to_string_lossy().chars().any(|c| "%!&|<>^\"\r\n".contains(c)), "{}: unsafe batch path", p.id);
    }
    Ok(kind)
}

/// Fully constructed native command for a single generation. Only the
/// supervisor's job owner may execute this request.
pub(crate) struct ResolvedLaunch {
    pub(crate) target: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) executable: PathBuf,
    pub(crate) command_line: String,
    pub(crate) cwd: PathBuf,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) id: String,
    pub(crate) name: String,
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
    ensure!(p.target.is_file(), "{}: application file not found or inaccessible", p.name);
    ensure!(p.executable.is_file(), "{}: runtime executable not found or inaccessible", p.name);
    ensure!(p.cwd.is_dir(), "{}: working directory not found or inaccessible", p.name);
    Ok(Vec::new())
}

pub(crate) fn resolve(p: &ProcessConfig) -> Result<ResolvedLaunch> {
    let kind = validate(p)?;
    let path = p.program.to_str().context("non-Unicode program path")?;
    let (executable, command_line) = match kind {
        TargetKind::Exe => {
            let mut cmd = quote(path);
            for arg in &p.args { cmd.push(' '); cmd.push_str(&quote(arg)); }
            (p.program.clone(), cmd)
        }
        TargetKind::Batch => {
            // Never resolve cmd.exe through PATH or a user-controlled COMSPEC.
            let mut buf = vec![0u16; 32768];
            let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
            ensure!(len > 0 && len < buf.len(), "cannot resolve Windows system directory");
            let exe = PathBuf::from(String::from_utf16(&buf[..len])?).join("cmd.exe");
            let cmd = format!("{} /D /V:OFF /S /C \"\"{}\"\"", quote(exe.to_str().context("system path")?), path);
            (exe, cmd)
        }
    };
    Ok(ResolvedLaunch { target: p.program.clone(), args: p.args.clone(), executable, command_line, cwd: p.cwd.clone(), env: p.env.clone(),
        id: p.id.clone(), name: p.name.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(program: &str, args: Vec<String>) -> ProcessConfig {
        ProcessConfig { id: "resolver".into(), name: "Resolver".into(), program: program.into(),
            cwd: r"C:\Program Files".into(), args, autostart: false, autorestart: false, env: Default::default() }
    }

    #[test]
    fn native_executable_keeps_argument_boundaries() {
        let p = entry(r"C:\Program Files\Example.EXE", vec!["".into(), r"C:\a b\".into(), "a\"b".into()]);
        let r = resolve(&p).unwrap();
        assert_eq!(r.executable, p.program);
        assert_eq!(r.command_line, r#""C:\Program Files\Example.EXE" "" "C:\a b\\" "a\"b""#);
        assert_eq!(r.cwd, p.cwd);
    }

    #[test]
    fn batch_uses_system_interpreter_and_original_path() {
        let p = entry(r"C:\Program Files\original.CmD", vec![]);
        let r = resolve(&p).unwrap();
        assert!(r.executable.is_absolute());
        assert_eq!(r.executable.file_name().unwrap(), "cmd.exe");
        assert_eq!(r.command_line, format!(r#"{} /D /V:OFF /S /C ""C:\Program Files\original.CmD"""#, quote(r.executable.to_str().unwrap())));
        assert!(resolve(&entry(r"C:\a&b.cmd", vec![])).is_err());
        assert!(resolve(&entry(r"C:\a.bat", vec!["arg".into()])).is_err());
        assert!(resolve(&entry(r"C:\a.txt", vec![])).is_err());
    }
}
