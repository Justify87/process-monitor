//! Automatic application identity, distinct from process-instance evidence
//! and job ownership. Resolve filesystem aliases only on a native worker.
use crate::launch::{ResolvedLaunch, TargetKind};
use anyhow::{Context, Result, ensure};
use std::{fs::OpenOptions, mem::size_of, os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix}};
use windows_sys::Win32::Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx};

#[derive(Clone, Debug)]
pub(crate) struct FileIdentity {
    path: PathBuf,
    id: (u64, [u8; 16]),
    local: bool,
}
impl FileIdentity {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let path = std::fs::canonicalize(path).context("resolve application identity path")?;
        let file = OpenOptions::new().access_mode(0x80).share_mode(7).open(&path)
            .context("open application for identity inspection")?;
        ensure!(file.metadata()?.is_file(), "application identity must refer to a file");
        let mut info = FILE_ID_INFO::default();
        if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32) } == 0 {
            return Err(std::io::Error::last_os_error()).context("read application file identity");
        }
        let local = matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
        Ok(Self { path, id: (info.VolumeSerialNumber, info.FileId.Identifier), local })
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        // IDs are scoped to a computer/volume, not globally unique across
        // servers. Never equate unrelated UNC files by volume serial alone.
        self.path == other.path || (self.local && other.local && self.id == other.id)
    }
}

/// Optional user-confirmed child process: file identity plus argument
/// tokens that must occur in order (not necessarily adjacent).
#[derive(Clone, Debug)]
pub(crate) struct Selector {
    file: FileIdentity,
    args: Vec<String>,
}
fn ordered_subset(needle: &[String], haystack: &[String]) -> bool {
    let mut rest = haystack.iter();
    needle.iter().all(|token| rest.any(|candidate| candidate == token))
}
impl Selector {
    pub(crate) fn open(child: &crate::config::ChildIdentity) -> Result<Self> {
        Ok(Self { file: FileIdentity::open(&child.executable).context("child process identity")?, args: child.args.clone() })
    }
    pub(crate) fn matches_file(&self, file: &FileIdentity) -> bool { self.file.matches(file) }
    pub(crate) fn matches_args(&self, args: &[String]) -> bool { ordered_subset(&self.args, args) }
    fn covers(&self, file: &FileIdentity, args: &[String]) -> bool { self.matches_file(file) && self.matches_args(args) }
    fn overlaps(&self, other: &Self) -> bool {
        self.file.matches(&other.file) && (ordered_subset(&self.args, &other.args) || ordered_subset(&other.args, &self.args))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Claim {
    kind: TargetKind,
    file: FileIdentity,
    args: Vec<String>,
    child: Option<Selector>,
}
impl Claim {
    pub(crate) fn from_launch(launch: &ResolvedLaunch) -> Result<Self> {
        Ok(Self { kind: launch.kind, file: FileIdentity::open(&launch.target)?,
            args: if launch.kind == TargetKind::Exe { launch.args.clone() } else { Vec::new() },
            child: launch.child.as_ref().map(Selector::open).transpose().or_else(|e| {
                // A launcher may create its child EXE on first run. A file
                // that does not exist cannot be running; other errors fail.
                if e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)) {
                    Ok(None)
                } else { Err(e) }
            })? })
    }
    /// The automatic identity is frozen for a generation; only the optional
    /// child selector may change through a profile edit.
    pub(crate) fn with_child(&self, child: Option<Selector>) -> Self { Self { child, ..self.clone() } }
    pub(crate) fn child(&self) -> Option<&Selector> { self.child.as_ref() }
    fn exe_covered_by(&self, selector: &Selector) -> bool {
        self.kind == TargetKind::Exe && selector.covers(&self.file, &self.args)
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        (self.kind == other.kind && self.file.matches(&other.file) && self.args == other.args)
            || self.child.as_ref().is_some_and(|mine| other.exe_covered_by(mine)
                || other.child.as_ref().is_some_and(|theirs| mine.overlaps(theirs)))
            || other.child.as_ref().is_some_and(|theirs| self.exe_covered_by(theirs))
    }
    pub(crate) fn matches_file(&self, file: &FileIdentity) -> bool { self.file.matches(file) }
    pub(crate) fn matches_args(&self, args: &[String]) -> bool { self.args == args }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::ProcessConfig, launch};
    #[test]
    fn native_file_identity_and_entrypoint_semantics() {
        let root = std::env::temp_dir().join(format!("pm-identity-{}", crate::config::random_token().unwrap()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(root.clone());
        let a = root.join("First.py");
        let alias = root.join("Alias.py");
        let b = root.join("Second.py");
        std::fs::write(&a, b"# fixture").unwrap();
        std::fs::hard_link(&a, &alias).unwrap();
        std::fs::write(&b, b"# fixture").unwrap();
        let config = |program: PathBuf, runtime: &str, arg: &str| ProcessConfig {
            id: "fixture".into(), name: "fixture".into(), program, runtime: Some(runtime.into()),
            cwd: root.clone(), args: vec![arg.into()], autostart: false, restart_policy: crate::config::RestartPolicy::Never,
            allow_multiple_instances: false, env: Default::default(), child: None, action: Vec::new(), web_url: None,
        };
        let claim = |p: ProcessConfig| Claim::from_launch(&launch::resolve(&p, false).unwrap()).unwrap();
        let first = claim(config(a.clone(), r"C:\PythonA\python.exe", "port=1"));
        assert!(first.matches(&claim(config(a, r"C:\PythonB\python.exe", "port=2"))));
        assert!(first.matches(&claim(config(alias, r"C:\PythonB\python.exe", "other"))));
        assert!(!first.matches(&claim(config(b, r"C:\PythonA\python.exe", "port=1"))));
        let executable = root.join("fixture.exe");
        std::fs::write(&executable, b"identity only").unwrap();
        let exe = |arg: &str| {
            let mut p = config(executable.clone(), r"C:\PythonA\python.exe", arg);
            p.runtime = None;
            claim(p)
        };
        assert!(exe("AbC").matches(&exe("AbC")));
        assert!(!exe("AbC").matches(&exe("abc")));
        // Child selectors supplement the automatic launcher identity.
        let launcher = root.join("launcher.cmd");
        std::fs::write(&launcher, b"@rem fixture").unwrap();
        let batch = |child: Option<Vec<&str>>| {
            let mut p = config(launcher.clone(), "", "");
            p.runtime = None;
            p.args.clear();
            p.child = child.map(|args| crate::config::ChildIdentity { executable: executable.clone(),
                args: args.into_iter().map(String::from).collect() });
            claim(p)
        };
        assert!(batch(None).matches(&batch(Some(vec![]))));
        assert!(!batch(None).matches(&exe("AbC")));
        assert!(batch(Some(vec!["AbC"])).matches(&exe("AbC")));
        assert!(exe("AbC").matches(&batch(Some(vec![]))));
        assert!(!batch(Some(vec!["abc"])).matches(&exe("AbC")));
        assert!(batch(Some(vec!["a", "c"])).matches(&batch(Some(vec!["a"]))));
        assert!(ordered_subset(&["a".into(), "c".into()], &["a".into(), "b".into(), "c".into()]));
        assert!(!ordered_subset(&["c".into(), "a".into()], &["a".into(), "b".into(), "c".into()]));
        let other = root.join("Other.exe");
        std::fs::write(&other, b"identity only").unwrap();
        let unrelated = Claim::from_launch(&launch::resolve(&ProcessConfig { program: other, runtime: None,
            args: vec!["AbC".into()], ..config(executable.clone(), "", "") }, false).unwrap()).unwrap();
        assert!(!batch(Some(vec![])).matches(&unrelated));
    }
}
