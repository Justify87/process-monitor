//! Local network identity for the optional LAN dashboard: the names that
//! refer to this machine (DNS rebinding protection) and its reachable
//! IPv4 addresses (shown to the user). Read fresh from Windows on demand so
//! adapter changes such as Tailscale connecting need no restart.
use anyhow::{Result, ensure};
use std::net::{IpAddr, Ipv4Addr};

pub struct Local {
    /// Lowercase DNS host name of this computer.
    pub hostname: String,
    /// Lowercase fully qualified names of this computer, hostname included.
    pub names: Vec<String>,
    /// IPv4 addresses of operational non-loopback adapters.
    pub addresses: Vec<Ipv4Addr>,
}

fn computer_name(format: i32) -> Result<String> {
    use windows_sys::Win32::System::SystemInformation::GetComputerNameExW;
    let mut len = 0u32;
    unsafe { GetComputerNameExW(format, std::ptr::null_mut(), &mut len); }
    ensure!(len > 0 && len <= 1024, "computer name unavailable");
    let mut buffer = vec![0u16; len as usize];
    ensure!(unsafe { GetComputerNameExW(format, buffer.as_mut_ptr(), &mut len) } != 0, "computer name unavailable");
    Ok(String::from_utf16(&buffer[..len as usize])?.to_ascii_lowercase())
}

unsafe fn wide_string(text: *const u16) -> String {
    if text.is_null() { return String::new(); }
    let mut len = 0;
    while len < 256 && unsafe { *text.add(len) } != 0 { len += 1; }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) }).to_ascii_lowercase()
}

pub fn local() -> Result<Local> {
    use windows_sys::Win32::{NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
        Networking::WinSock::{AF_INET, SOCKADDR_IN}};
    use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, ComputerNameDnsFullyQualified};
    let hostname = computer_name(ComputerNameDnsHostname)?;
    let mut names = vec![hostname.clone(), computer_name(ComputerNameDnsFullyQualified)?];
    let mut addresses = Vec::new();
    let mut size = 16 * 1024u32;
    let mut buffer: Vec<u64> = Vec::new();
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_FRIENDLY_NAME;
    for _ in 0..4 {
        ensure!(size <= 4 * 1024 * 1024, "network adapter list unexpectedly large");
        buffer.resize((size as usize).div_ceil(8), 0);
        let code = unsafe { GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null(), buffer.as_mut_ptr().cast(), &mut size) };
        if code == 111 { continue; } // ERROR_BUFFER_OVERFLOW; adapters may change between calls
        if code == 232 { return Ok(Local { hostname, names, addresses }); } // ERROR_NO_DATA
        ensure!(code == 0, "query network adapters ({code})");
        let mut adapter = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while let Some(a) = unsafe { adapter.as_ref() } {
            if a.OperStatus == IfOperStatusUp && a.IfType != IF_TYPE_SOFTWARE_LOOPBACK {
                let suffix = unsafe { wide_string(a.DnsSuffix) };
                if !suffix.is_empty() { names.push(format!("{hostname}.{suffix}")); }
                let mut unicast = a.FirstUnicastAddress;
                while let Some(u) = unsafe { unicast.as_ref() } {
                    let address = u.Address.lpSockaddr.cast::<SOCKADDR_IN>();
                    if !address.is_null() && u.Address.iSockaddrLength as usize >= size_of::<SOCKADDR_IN>() {
                        let ip = Ipv4Addr::from(u32::from_be(unsafe { (*address).sin_addr.S_un.S_addr }));
                        if !ip.is_loopback() && !ip.is_link_local() && !addresses.contains(&ip) { addresses.push(ip); }
                    }
                    unicast = u.Next;
                }
            }
            adapter = a.Next;
        }
        names.sort();
        names.dedup();
        return Ok(Local { hostname, names, addresses });
    }
    anyhow::bail!("network adapters changed during query")
}

/// Accept only Host headers that address this machine at the active port:
/// IP literals, localhost, its own DNS names and its Tailscale MagicDNS
/// name (`hostname.<tailnet>.ts.net`). Any other name could be a website
/// rebound to this address. `local` is consulted only for other names.
pub fn host_allowed(host: &str, port: u16, local: impl FnOnce() -> Option<Local>) -> bool {
    let (name, given) = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, rest)) if ip.parse::<std::net::Ipv6Addr>().is_ok() => (ip, rest.strip_prefix(':').or(rest.is_empty().then_some(""))),
            _ => return false,
        },
        None => match host.rsplit_once(':') { Some((name, p)) => (name, Some(p)), None => (host, Some("")) },
    };
    let port_ok = match given { Some("") => port == 80, Some(p) => p.parse::<u16>().is_ok_and(|p| p == port), None => false };
    if !port_ok || name.is_empty() { return false; }
    if host.starts_with('[') || name.parse::<IpAddr>().is_ok() { return true; }
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    if name == "localhost" { return true; }
    let Some(local) = local() else { return false; };
    local.names.contains(&name)
        || name.strip_suffix(".ts.net").and_then(|rest| rest.split_once('.')).is_some_and(|(first, _)| first == local.hostname)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local() -> Option<Local> {
        Some(Local { hostname: "studio".into(), names: vec!["studio".into(), "studio.fritz.box".into()], addresses: vec![] })
    }
    #[test]
    fn host_allowlist_rejects_foreign_names() {
        for host in ["127.0.0.1:8787", "192.168.1.20:8787", "100.101.102.103:8787", "[::1]:8787", "localhost:8787",
            "STUDIO:8787", "studio.fritz.box:8787", "studio.fritz.box.:8787", "studio.tail1234.ts.net:8787"] {
            assert!(host_allowed(host, 8787, local), "{host}");
        }
        for host in ["evil.example:8787", "studio.evil.example:8787", "other.tail1234.ts.net:8787", "studio.ts.net:8787",
            "127.0.0.1:8788", "127.0.0.1", "localhost:", ":8787", "[::1", "[evil]:8787", "studio:8787:1", ""] {
            assert!(!host_allowed(host, 8787, local), "{host}");
        }
        assert!(host_allowed("192.168.1.20", 80, local));
        assert!(!host_allowed("studio:8787", 8787, || None));
    }
}
