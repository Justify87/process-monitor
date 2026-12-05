#[cfg(windows)]
mod config;
#[cfg(windows)]
mod job;
#[cfg(windows)]
mod manager;
#[cfg(windows)]
mod web;
#[cfg(windows)]
mod service;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use std::{ffi::OsStr, path::PathBuf};
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().context("usage: process-monitor.exe <run|service> <absolute config.toml>")?;
    if mode == OsStr::new("--version") && args.next().is_none() {
        println!("process-monitor {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let config = PathBuf::from(args.next().context("missing config path")?);
    ensure!(config.is_absolute() && args.next().is_none(), "absolute config path required; no extra arguments");
    if mode == OsStr::new("service") {
        service::dispatch()?;
    } else if mode == OsStr::new("run") {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        runtime.block_on(web::run(&config, async {
            let _ = tokio::signal::ctrl_c().await;
        }, || { println!("Process Monitor is ready."); Ok(()) }, || Ok(())))?;
    } else {
        anyhow::bail!("unknown mode; use run or service");
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Process Monitor requires Windows 10 or later.");
    std::process::exit(1);
}
