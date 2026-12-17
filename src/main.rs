#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod config;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod desktop_session;
#[cfg(windows)]
mod job;
#[cfg(windows)]
mod launch;
#[cfg(windows)]
mod identity;
#[cfg(windows)]
mod observation;
#[cfg(windows)]
mod terminal;
#[cfg(windows)]
mod history;
#[cfg(windows)]
mod environment;
#[cfg(windows)]
mod manager;
#[cfg(windows)]
mod action;
#[cfg(windows)]
mod web;
#[cfg(windows)]
mod network;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod supervisor;
#[cfg(windows)]
mod startup;
#[cfg(windows)]
mod picker;
#[cfg(windows)]
mod diagnostics;
#[cfg(windows)]
mod service_security;
#[cfg(windows)]
mod service_account;

#[cfg(windows)]
fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == "--native-picker") {
        let result = if args.len() == 3 {
            args[2].to_str().and_then(picker::Kind::parse)
                .ok_or_else(|| anyhow::anyhow!("invalid native picker role")).and_then(picker::host)
        } else { Err(anyhow::anyhow!("invalid native picker arguments")) };
        if result.is_err() { std::process::exit(1); }
        return;
    }
    if args.len() == 3 && args[1] == "--service-admin" {
        let result = args[2].to_str().and_then(service::AdminAction::parse)
            .ok_or_else(|| anyhow::anyhow!("Unknown native service operation")).and_then(service::admin);
        match result {
            Ok(true) => std::process::exit(0), Ok(false) => std::process::exit(2),
            Err(e) => { desktop::show_error(&format!("Windows service operation failed.\n\n{e:#}")); std::process::exit(1); }
        }
    }
    // Internal supervisor has no tray and never attaches to the caller's console.
    if args.get(1).is_some_and(|arg| arg == "--desktop-supervisor") {
        let result = (|| -> anyhow::Result<()> {
            let separate = args.len() == 3 && args[2] == "--separate";
            anyhow::ensure!(args.len() == 2 || separate, "invalid supervisor arguments");
            let path = desktop::default_config()?;
            let lock = config::acquire(&path)?;
            diagnostics::initialize(&path)?;
            supervisor::run(path, lock, separate)
        })();
        if let Err(e) = result { tracing::error!(error = %e, "desktop supervisor failed"); std::process::exit(1); }
        return;
    }
    let desktop = args.len() == 1 || (args.len() == 2 && args[1].to_str().is_some_and(|s| matches!(s, "--login" | "--login-dashboard")));
    if !desktop && args.get(1).is_none_or(|arg| arg != "service") {
        // Preserve redirected streams (including CI). Attach only when the
        // GUI-subsystem process has no stdout/stderr supplied by its caller.
        desktop::attach_cli_console();
    }
    if let Err(e) = run(desktop) {
        tracing::error!(error = %e, "monitor failed");
        eprintln!("{e:#}");
        if desktop { desktop::show_error(&format!("Process Monitor could not start or complete shutdown.\n\n{e:#}\n\nSee monitor.log in the ProcessMonitor folder under LocalAppData.")); }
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
    if mode.as_deref() == Some(OsStr::new("--licenses")) && args.next().is_none() {
        print!("{}\n{}", include_str!("../LICENSE"), include_str!("../THIRD_PARTY_NOTICES.txt"));
        return Ok(());
    }
    if mode.as_deref() == Some(OsStr::new("uninstall-service")) && args.next().is_none() {
        return service::uninstall();
    }
    if mode.as_deref() == Some(OsStr::new("install-service")) {
        let source = args.next().map(PathBuf::from);
        ensure!(args.next().is_none() && source.as_ref().is_none_or(|p| p.is_absolute()), "optional absolute service configuration path required");
        return service::install(source.as_deref());
    }
    // Repeat manual activation is an explicit request to reopen the existing
    // dashboard. The cold-start preference is independent of login flags.
    let open_existing = mode.as_deref() != Some(OsStr::new("--login"));
    let separate = if interactive {
        match desktop::choose_startup(mode.is_some(), open_existing)? {
            desktop::StartupChoice::Desktop => false,
            desktop::StartupChoice::SeparateDesktop => true,
            desktop::StartupChoice::Exit => return Ok(()),
        }
    } else { false };
    let config = if interactive { desktop::default_config()? }
        else { PathBuf::from(args.next().context("usage: process-monitor.exe [run|service|install-service|open <absolute config.toml>]")?) };
    ensure!(config.is_absolute() && args.next().is_none(), "absolute config path required; no extra arguments");
    match mode.as_deref().and_then(OsStr::to_str) {
        Some("service") => service::dispatch(),
        Some("open") => {
            match config::acquire(&config) {
                Ok(_) => anyhow::bail!("Monitor is not running. Start it first."),
                Err(e) if is_locked(&e) => desktop::open_browser(&config::existing_url(&config)?),
                Err(e) => Err(e),
            }
        }
        None | Some("run" | "--login" | "--login-dashboard") => {
            if interactive {
                let launch_override = mode.as_deref().map(|flag| flag == OsStr::new("--login-dashboard"));
                return tray::run(config, launch_override, separate);
            }
            let lock = config::acquire(&config)?;
            diagnostics::initialize(&config)?;
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            let (stop, _) = tokio::sync::watch::channel(false);
            let stop_on_signal = stop.clone();
            runtime.block_on(web::run(&config, stop, async move {
                let _ = tokio::signal::ctrl_c().await;
                stop_on_signal.send_replace(true);
            }, |url, _| {
                config::record_url(&lock, url)?;
                println!("Process Monitor is ready.");
                Ok(())
            }, || { lock.set_len(0)?; Ok(()) }, None, web::Mode::Foreground))
        }
        _ => anyhow::bail!("unknown command"),
    }
}

#[cfg(windows)]
pub(crate) fn is_locked(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.raw_os_error(), Some(32 | 33)))
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Process Monitor requires Windows 10 or later.");
    std::process::exit(1);
}
