//! Use the installed Windows SDK resource compiler; no additional build crate.
use std::{env, fs, path::{Path, PathBuf}, process::Command};

fn resource_compiler() -> PathBuf {
    if let (Some(dir), Some(version)) = (env::var_os("WindowsSdkDir"), env::var_os("WindowsSDKVersion")) {
        let version = version.to_string_lossy();
        let path = PathBuf::from(dir).join("bin").join(version.trim_end_matches(['\\','/'])).join("x64").join("rc.exe");
        if path.is_file() { return path; }
    }
    // Cargo's MSVC linker discovery does not put RC on PATH in every shell.
    // Read the documented installed SDK root instead of hardcoding its version.
    let reg = PathBuf::from(env::var_os("SystemRoot").expect("Windows SystemRoot")).join("System32").join("reg.exe");
    for view in ["/reg:32", "/reg:64"] {
        let output = Command::new(&reg).args(["query", r"HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots",
            "/v", "KitsRoot10", view]).output();
        let Ok(output) = output else { continue; };
        if !output.status.success() { continue; }
        let text = String::from_utf8_lossy(&output.stdout);
        let Some((_, root)) = text.lines().find(|line| line.contains("KitsRoot10") && line.contains("REG_SZ"))
            .and_then(|line| line.split_once("REG_SZ")) else { continue; };
        let bin = PathBuf::from(root.trim()).join("bin");
        let Ok(entries) = fs::read_dir(bin) else { continue; };
        let newest = entries.filter_map(Result::ok).filter_map(|entry| {
            let name = entry.file_name();
            let version = name.to_str()?.split('.').map(str::parse::<u32>).collect::<Result<Vec<_>,_>>().ok()?;
            let rc = entry.path().join("x64").join("rc.exe");
            rc.is_file().then_some((version, rc))
        }).max_by(|a,b| a.0.cmp(&b.0));
        if let Some((_, path)) = newest { return path; }
    }
    panic!("Windows SDK resource compiler rc.exe not found; install Windows SDK with the MSVC Rust toolchain");
}
fn main() {
    println!("cargo:rerun-if-changed=assets/process-monitor.ico");
    println!("cargo:rerun-if-changed=assets/process-monitor.rc");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    assert_eq!(env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"), "Windows build requires the MSVC toolchain");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"));
    for file in ["process-monitor.ico", "process-monitor.rc"] {
        fs::copy(root.join("assets").join(file), out.join(file)).expect("copy original icon resource");
    }
    let status = Command::new(resource_compiler()).current_dir(&out)
        .args(["/nologo", "/fo", "process-monitor.res", "process-monitor.rc"])
        .status().expect("run Windows SDK resource compiler");
    assert!(status.success(), "Windows icon resource compilation failed");
    println!("cargo:rustc-link-arg-bins={}", out.join(Path::new("process-monitor.res")).display());
}
