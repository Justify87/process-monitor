//! One native lifecycle signal per verified desktop supervisor instance.
//! Jobs, ConPTY, configuration, and HTTP remain exclusively in the supervisor.
use anyhow::{Context, Result, ensure};
use std::{io::{BufRead, BufReader, Write}, net::TcpStream, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, time::Duration};
use windows_sys::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT}, System::Threading::{CreateEventW, OpenEventW, SetEvent, ResetEvent, WaitForSingleObject, EVENT_MODIFY_STATE}};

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
    pub fn open(url: &str) -> Result<Self> {
        let (_, token) = endpoint(url)?;
        let name = Self::name(token)?;
        Self::owned(unsafe { OpenEventW(0x00100000 /* SYNCHRONIZE */ | EVENT_MODIFY_STATE, 0, name.as_ptr()) })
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
    pub fn signaled(&self) -> Result<bool> {
        match unsafe { WaitForSingleObject(self.raw(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(std::io::Error::last_os_error()).context("read desktop exit event"),
        }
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

pub fn request_attach(url: &str) -> Result<()> { post(url, "/api/desktop/attach") }

pub fn report_browser_failure(url: &str) -> Result<()> { post(url, "/api/desktop/browser-failure") }

fn post(url: &str, path: &str) -> Result<()> {
    let (host, token) = endpoint(url)?;
    let address = host.parse().context("invalid desktop address")?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    write!(stream, "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    let mut response = String::new();
    BufReader::new(stream).read_line(&mut response)?;
    ensure!(response.starts_with("HTTP/1.1 202 "), "Desktop lifecycle request was not accepted. The supervisor may be stopping or the saved exit preference may have changed; try again.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_event_reconnects_without_recreating_supervisor() {
        let token = crate::config::random_token().unwrap();
        let event = ExitEvent::create(&token).unwrap();
        let tray = ExitEvent::open(&format!("http://127.0.0.1:8787/#{token}")).unwrap();
        assert!(!tray.signaled().unwrap());
        event.signal().unwrap();
        assert!(tray.signaled().unwrap());
        tray.reset().unwrap();
        assert!(!event.signaled().unwrap());
        assert!(ExitEvent::open("http://example.org:8787/#bad").is_err());
    }
}
