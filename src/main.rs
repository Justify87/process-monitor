#[cfg(windows)]
mod config;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod job;
#[cfg(windows)]
mod manager;
#[cfg(windows)]
mod web;
#[cfg(windows)]
mod service;

#[cfg(windows)]
fn main() {
    let desktop = std::env::args_os().len() == 1;
    if let Err(e) = run(desktop) {
        tracing::error!(error = %e, "monitor failed");
        eprintln!("{e:#}");
        if desktop { desktop::show_error(&format!("Process Monitor could not start.\n\n{e:#}\n\nSee monitor.log in %LOCALAPPDATA%\\ProcessMonitor.")); }
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run(interactive: bool) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use std::{ffi::OsStr, path::PathBuf};
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if mode.as_deref() == Some(OsStr::new("--version")) && args.next().is_none() {
        println!("process-monitor {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if mode.as_deref() == Some(OsStr::new("uninstall-service")) && args.next().is_none() {
        return service::uninstall();
    }
    let config = if interactive { desktop::default_config()? }
        else { PathBuf::from(args.next().context("usage: process-monitor.exe [run|service|install-service|open <absolute config.toml>]")?) };
    ensure!(config.is_absolute() && args.next().is_none(), "absolute config path required; no extra arguments");
    match mode.as_deref().and_then(OsStr::to_str) {
        Some("service") => service::dispatch(),
        Some("install-service") => service::install(&config),
        Some("open") => {
            let c = config::Config::load(&config)?;
            desktop::open_browser(&format!("http://127.0.0.1:{}/#{}", c.port, c.token))
        }
        None | Some("run") => {
            let _lock = config::acquire(&config)?;
            desktop::diagnostics(&config)?;
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            runtime.block_on(web::run(&config, async {
                let _ = tokio::signal::ctrl_c().await;
            }, |url| {
                println!("Process Monitor is ready.");
                if interactive { desktop::open_browser(url)?; desktop::hide_private_console(); }
                Ok(())
            }, || Ok(()), true))?;
            Ok(())
        }
        _ => anyhow::bail!("unknown command"),
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Process Monitor requires Windows 10 or later.");
    std::process::exit(1);
}
