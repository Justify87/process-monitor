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
            // Only open a monitor which actually owns this configuration lock.
            match config::acquire(&config) {
                Ok(_) => anyhow::bail!("Monitor is not running. Start it first."),
                Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.raw_os_error(), Some(32 | 33))) => {
                    desktop::open_browser(&config::existing_url(&config)?)
                }
                Err(e) => Err(e),
            }
        }
        None | Some("run") => {
            let mut lock = match config::acquire(&config) {
                Ok(lock) => lock,
                Err(e) if interactive && e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.raw_os_error(), Some(32 | 33))) => {
                    return open_interactive(&config::existing_url(&config)?);
                }
                Err(e) => return Err(e),
            };
            desktop::diagnostics(&config)?;
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            runtime.block_on(web::run(&config, async {
                let _ = tokio::signal::ctrl_c().await;
            }, |url| {
                config::record_url(&mut lock, url)?;
                println!("Process Monitor is ready.");
                if interactive {
                    match open_interactive(url) {
                        Ok(()) => desktop::hide_private_console(),
                        Err(e) => {
                            tracing::warn!(error = %e, "automatic browser launch failed");
                            desktop::show_error(&format!("The monitor is ready, but Windows could not open your browser.\n\nOpen this address manually after closing this dialog:\n{url}"));
                        }
                    }
                }
                Ok(())
            }, || Ok(()), true))?;
            Ok(())
        }
        _ => anyhow::bail!("unknown command"),
    }
}

#[cfg(windows)]
fn open_interactive(url: &str) -> anyhow::Result<()> {
    // Documented opt-out for headless use; tests exercise the real no-args startup.
    if std::env::var("PM_NO_BROWSER").as_deref() == Ok("1") { return Ok(()); }
    desktop::open_browser(url)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Process Monitor requires Windows 10 or later.");
    std::process::exit(1);
}
