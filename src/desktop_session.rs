//! One native lifecycle signal per verified desktop supervisor instance.
//! Jobs, ConPTY, configuration, and HTTP remain exclusively in the supervisor.
use anyhow::{Context, Result, ensure};
use std::{io::{Read, Write}, net::TcpStream, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT}, System::Threading::{CreateEventW, OpenEventW, SetEvent, ResetEvent, WaitForSingleObject}};

pub struct ExitEvent(OwnedHandle);
impl ExitEvent {
    fn name(token: &str) -> Result<Vec<u16>> {
        ensure!(token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()), "invalid desktop instance identity");
        // Never expose the bearer credential as a kernel object name.
        // Windows 10's CNG SHA-256 pseudo-handle needs no provider lifetime.
        use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
        let mut digest = [0u8; 32];
        let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0,
            token.as_ptr(), token.len() as u32, digest.as_mut_ptr(), digest.len() as u32) };
        ensure!(status == 0, "derive desktop event identity");
        let key: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!("Local\\ProcessMonitor.TrayExit.{key}").encode_utf16().chain(Some(0)).collect())
    }
    pub fn create(token: &str) -> Result<Self> {
        let name = Self::name(token)?;
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        let existing = unsafe { windows_sys::Win32::Foundation::GetLastError() } == 183;
        let event = Self::owned(handle)?;
        ensure!(!existing, "desktop event identity already exists");
        Ok(event)
    }
    pub fn anonymous() -> Result<Self> {
        Self::owned(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) })
    }
    fn owned(handle: HANDLE) -> Result<Self> {
        if handle.is_null() { return Err(std::io::Error::last_os_error()).context("open desktop lifecycle event"); }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }
    pub fn raw(&self) -> HANDLE { self.0.as_raw_handle() }
    pub fn signal(&self) -> Result<()> {
        ensure!(unsafe { SetEvent(self.raw()) } != 0, "signal desktop exit: {}", std::io::Error::last_os_error());
        Ok(())
    }
    pub fn reset(&self) -> Result<()> {
        ensure!(unsafe { ResetEvent(self.raw()) } != 0, "reset desktop exit: {}", std::io::Error::last_os_error());
        Ok(())
    }
    pub fn signaled(&self) -> Result<bool> { event_signaled(self.raw()) }
}

fn event_signaled(handle: HANDLE) -> Result<bool> {
    match unsafe { WaitForSingleObject(handle, 0) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(std::io::Error::last_os_error()).context("read desktop exit event"),
    }
}

/// The tray can wait for a confirmed detach, but cannot change that state.
pub struct ExitWaiter(OwnedHandle);
impl ExitWaiter {
    pub fn open(url: &str) -> Result<Self> {
        let (_, token) = endpoint(url)?;
        let name = ExitEvent::name(token)?;
        let event = ExitEvent::owned(unsafe { OpenEventW(0x00100000 /* SYNCHRONIZE */, 0, name.as_ptr()) })?;
        Ok(Self(event.0))
    }
    pub fn raw(&self) -> HANDLE { self.0.as_raw_handle() }
    pub fn signaled(&self) -> Result<bool> { event_signaled(self.raw()) }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopPreferences {
    pub open_dashboard_on_launch: bool,
    pub stop_managed_on_exit: bool,
}
impl DesktopPreferences {
    pub fn wire(&self) -> String {
        format!("open_dashboard_on_launch = {}\nstop_managed_on_exit = {}\n",
            self.open_dashboard_on_launch, self.stop_managed_on_exit)
    }
}

fn endpoint(url: &str) -> Result<(&str, &str)> {
    let (host, token) = url.strip_prefix("http://").and_then(|s| s.split_once("/#")).context("invalid desktop endpoint")?;
    ensure!(host.strip_prefix("127.0.0.1:").and_then(|s| s.parse::<u16>().ok()).is_some_and(|p| p != 0), "invalid desktop host");
    ensure!(token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()), "invalid desktop credential");
    Ok((host, token))
}

// The URL is obtained from the existing verified owner record, never from a
// command line or arbitrary user input. Use the existing authenticated API.
pub fn request_exit(url: &str, stop: bool) -> Result<()> {
    post(url, &format!("/api/quit?stop_managed_on_exit={stop}"))
}

pub fn request_attach(url: &str) -> Result<bool> {
    let (status, _) = request(url, "POST", "/api/desktop/attach", false)?;
    match status {
        202 => Ok(true),
        503 => Ok(false),
        _ => anyhow::bail!("Desktop attachment rejected (HTTP {status})."),
    }
}

pub fn report_browser_failure(url: &str) -> Result<()> { post(url, "/api/desktop/browser-failure") }

/// Only these two small booleans are needed by the native client. The
/// endpoint is authenticated and the response is fixed-length, not streamed.
pub fn preferences(url: &str) -> Result<Option<DesktopPreferences>> {
    match owner_preferences(url)? {
        OwnerPreferences::Desktop(value) => Ok(Some(value)),
        OwnerPreferences::Other => Ok(None),
        OwnerPreferences::Stopping => anyhow::bail!("Desktop supervisor is stopping. Try opening Process Monitor again."),
    }
}

pub enum OwnerPreferences { Desktop(DesktopPreferences), Other, Stopping }

pub fn owner_preferences(url: &str) -> Result<OwnerPreferences> {
    let (status, body) = request(url, "GET", "/api/desktop/preferences", true)?;
    match status {
        200 => Ok(OwnerPreferences::Desktop(toml::from_str(std::str::from_utf8(&body)?)
            .context("invalid desktop preferences response")?)),
        404 => Ok(OwnerPreferences::Other),
        503 => Ok(OwnerPreferences::Stopping),
        _ => anyhow::bail!("Desktop preferences unavailable (HTTP {status}). Try opening Process Monitor again."),
    }
}

fn post(url: &str, path: &str) -> Result<()> {
    let (status, _) = request(url, "POST", path, false)?;
    ensure!(status == 202, "Desktop lifecycle request was not accepted (HTTP {status}). The supervisor may be stopping or the saved exit preference may have changed; try again.");
    Ok(())
}

fn remaining(deadline: Instant) -> Result<Duration> {
    let time = deadline.saturating_duration_since(Instant::now());
    ensure!(!time.is_zero(), "desktop request deadline exceeded");
    Ok(time.max(Duration::from_millis(1)))
}

fn request(url: &str, method: &str, path: &str, want_body: bool) -> Result<(u16, Vec<u8>)> {
    let (host, token) = endpoint(url)?;
    let address = host.parse().context("invalid desktop address")?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&address, remaining(deadline)?)?;
    let req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let mut bytes = req.as_bytes();
    while !bytes.is_empty() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        let n = stream.write(bytes)?;
        ensure!(n != 0, "desktop request connection closed");
        bytes = &bytes[n..];
    }
    let mut response = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let n = stream.read(&mut chunk)?;
        ensure!(n != 0, "desktop response ended before completion");
        response.extend_from_slice(&chunk[..n]);
        ensure!(response.len() <= 8192, "desktop response too large");
        if let Some(header_end) = response.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&response[..header_end])?;
            let mut lines = headers.split("\r\n");
            let status = lines.next().and_then(|line| line.strip_prefix("HTTP/1.1 "))
                .and_then(|line| line.split_whitespace().next()).and_then(|code| code.parse::<u16>().ok())
                .context("invalid desktop HTTP response")?;
            if !want_body || status != 200 { return Ok((status, Vec::new())); }
            let len = lines.find_map(|line| line.split_once(':').and_then(|(name, value)|
                name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok()).flatten()))
                .context("missing desktop response length")?;
            ensure!(len <= 1024, "desktop preferences response too large");
            let body_start = header_end + 4;
            if response.len() >= body_start + len {
                return Ok((status, response[body_start..body_start + len].to_vec()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_preferences_request_is_bounded_and_reads_the_typed_body() {
        use std::{net::TcpListener, sync::mpsc, thread};
        let token = crate::config::random_token().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/#{token}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 256];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0 && request.len() < 4096);
                request.extend_from_slice(&buf[..n]);
            }
            assert!(request.starts_with(b"GET /api/desktop/preferences HTTP/1.1\r\n"));
            let body = DesktopPreferences { open_dashboard_on_launch: true, stop_managed_on_exit: false }.wire();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            socket.write_all(&body.as_bytes()[..10]).unwrap();
            socket.write_all(&body.as_bytes()[10..]).unwrap();
        });
        let value = preferences(&url).unwrap().unwrap();
        server.join().unwrap();
        assert!(value.open_dashboard_on_launch && !value.stop_managed_on_exit);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/#{token}", listener.local_addr().unwrap());
        let (release, hold) = mpsc::channel::<()>();
        let (accepted, connected) = mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            // The peer supplies an incomplete response and remains connected.
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 60\r\n\r\nopen").unwrap();
            let _ = accepted.send(());
            let _ = hold.recv_timeout(Duration::from_secs(8));
        });
        let start = Instant::now();
        let result = preferences(&url);
        let elapsed = start.elapsed();
        let _ = release.send(());
        // Never join an accept() that did not observe the client.
        connected.recv_timeout(Duration::from_secs(1)).expect("fixture did not accept the request");
        server.join().unwrap();
        assert!(result.is_err() && elapsed < Duration::from_secs(6),
            "incomplete response did not respect the desktop deadline: {elapsed:?}");
    }

    #[test]
    fn named_event_reconnects_without_recreating_supervisor() {
        let token = crate::config::random_token().unwrap();
        let event = ExitEvent::create(&token).unwrap();
        let tray = ExitWaiter::open(&format!("http://127.0.0.1:8787/#{token}")).unwrap();
        assert_eq!(unsafe { WaitForSingleObject(tray.raw(), 0) }, WAIT_TIMEOUT);
        assert_eq!(unsafe { SetEvent(tray.raw()) }, 0, "tray must not have modify rights");
        event.signal().unwrap();
        assert_eq!(unsafe { WaitForSingleObject(tray.raw(), 0) }, WAIT_OBJECT_0);
        assert_eq!(unsafe { ResetEvent(tray.raw()) }, 0, "tray must not reset detach");
        event.reset().unwrap();
        assert!(!event.signaled().unwrap());
        assert!(ExitWaiter::open("http://example.org:8787/#bad").is_err());
    }
}
