//! Asks the home router to forward a UDP port to us, so the other player's
//! first packet gets through without hole punching. No dependencies.
//!
//! Two ways are tried, in order, within one time budget:
//!
//! - NAT-PMP (RFC 6886) on the gateway's port 5351, falling back to its
//!   successor PCP (RFC 6887) when the router answers "version 2 only".
//! - UPnP IGD: an SSDP search on the LAN multicast group, the router's
//!   device description over HTTP, then SOAP calls on its WANIPConnection
//!   or WANPPPConnection service.
//!
//! Finding the gateway without dependencies: the OS routing table is read
//! (`route print -4` on Windows, `/proc/net/route` on Linux, `route -n get
//! default` on macOS) and the default routes are tried first, preferring the
//! one on our LAN interface. Then the usual guesses, the LAN address ending
//! in .1 and .254, are added in case the table could not be read. All of
//! them are asked at once, so a wrong guess costs nothing.
//!
//! A mapping is kept until [`Mapping::remove`] is called; dropping it does
//! not remove it (the game keeps it across rematches).

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/// What the router's port list shows for our mappings.
pub const DESCRIPTION: &str = "Clay Fighter online";

const NATPMP_PORT: u16 = 5351;
/// Wait per NAT-PMP or PCP attempt, and how many attempts (1 + 2 retries).
const NATPMP_WAIT: Duration = Duration::from_millis(250);
const NATPMP_SENDS: u32 = 3;
const SSDP_ADDR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
/// The SSDP search is sent again after this long without an answer.
const SSDP_RESEND: Duration = Duration::from_millis(600);
/// After the first router answers, wait this much longer for others.
const SSDP_GRACE: Duration = Duration::from_millis(150);
const SEARCH_TARGETS: [&str; 4] = [
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
    "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
];
/// The most of an HTTP response we read.
const MAX_HTTP: usize = 256 * 1024;
/// Time allowed for [`Mapping::remove`].
const REMOVE_BUDGET: Duration = Duration::from_millis(1500);

/// A UDP port forwarded by the router.
#[derive(Debug)]
pub struct Mapping {
    /// The address the internet reaches us on: the router's public IPv4
    /// and the forwarded port. Put it in the join code's public part.
    pub external: SocketAddrV4,
    /// How it was made: "NAT-PMP", "PCP" or "UPnP".
    pub method: &'static str,
    /// The lease the router granted, in seconds; 0 means until removed.
    pub lease_secs: u32,
    how: How,
}

#[derive(Debug)]
enum How {
    NatPmp {
        gateway: SocketAddrV4,
        local: SocketAddrV4,
    },
    Pcp {
        gateway: SocketAddrV4,
        local: SocketAddrV4,
        nonce: [u8; 12],
    },
    Upnp {
        control_url: String,
        service: String,
        external_port: u16,
    },
}

impl Mapping {
    /// Asks the router to drop the mapping. Best effort: waits at most
    /// about a second and a half, and errors are ignored.
    pub fn remove(self) {
        let deadline = Instant::now() + REMOVE_BUDGET;
        match &self.how {
            How::NatPmp { gateway, local } => {
                let req = natpmp_map_request(local.port(), 0, 0);
                if let Some(mut socks) = open_gateways(*local.ip(), &[*gateway]) {
                    let _ = exchange(&mut socks, &req, deadline, |r| {
                        parse_natpmp_map(r, local.port()).is_some()
                    });
                }
            }
            How::Pcp {
                gateway,
                local,
                nonce,
            } => {
                let req = pcp_map_request(*local, 0, 0, nonce);
                if let Some(mut socks) = open_gateways(*local.ip(), &[*gateway]) {
                    let _ = exchange(&mut socks, &req, deadline, |r| {
                        parse_pcp_map(r, nonce).is_some()
                    });
                }
            }
            How::Upnp {
                control_url,
                service,
                external_port,
            } => {
                let args = [
                    ("NewRemoteHost", String::new()),
                    ("NewExternalPort", external_port.to_string()),
                    ("NewProtocol", "UDP".into()),
                ];
                let _ = soap(control_url, service, "DeletePortMapping", &args, deadline);
            }
        }
    }
}

/// Forwards UDP port `local.port()` on the router to `local` for
/// `lease_secs` seconds, trying NAT-PMP (then PCP) and then UPnP, all
/// within `budget` (about 3 seconds is right). `local`'s address may be
/// 0.0.0.0, meaning our LAN address. Blocks, so call it off the game
/// thread. Fails when the router speaks neither, refuses, or is itself
/// behind another NAT (its "public" address is private), where a mapping
/// would not help.
pub fn map_udp(local: SocketAddrV4, lease_secs: u32, budget: Duration) -> Result<Mapping, String> {
    let start = Instant::now();
    let deadline = start
        .checked_add(budget)
        .unwrap_or(start + Duration::from_secs(3600));
    let local = if local.ip().is_unspecified() {
        let ip = crate::link::lan_ipv4().ok_or("No network connection")?;
        SocketAddrV4::new(ip, local.port())
    } else {
        local
    };
    if local.ip().is_loopback() {
        return Err("No network connection".into());
    }
    let gateways: Vec<SocketAddrV4> = gateways(*local.ip())
        .into_iter()
        .map(|g| SocketAddrV4::new(g, NATPMP_PORT))
        .collect();
    // NAT-PMP answers within milliseconds when it is there; keep most of
    // the budget for UPnP.
    let pmp_deadline = deadline.min(start + NATPMP_WAIT * NATPMP_SENDS + Duration::from_millis(50));
    let pmp = match natpmp_map(local, &gateways, lease_secs, pmp_deadline) {
        Ok(m) => return Ok(m),
        Err(e) => e,
    };
    match upnp_map(local, lease_secs, deadline) {
        Ok(m) => Ok(m),
        Err(e) => Err(format!("NAT-PMP: {pmp}; UPnP: {e}")),
    }
}

/// True for an address the internet can reach: not private, shared
/// (100.64/10, carrier NAT), loopback, link-local or special.
fn is_public(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || (o[0] == 100 && o[1] & 0xC0 == 64))
}

const MSG_DOUBLE_NAT: &str =
    "the router's own internet address is private (another router or the provider's NAT is in front)";

/// Time left before `deadline`, never zero (socket timeouts refuse zero).
fn left(deadline: Instant) -> Option<Duration> {
    let d = deadline.checked_duration_since(Instant::now())?;
    (d >= Duration::from_millis(1)).then_some(d)
}

// ---------------------------------------------------------------- gateway

/// Gateways to try, best first: default routes from the OS, then guesses.
fn gateways(lan: Ipv4Addr) -> Vec<Ipv4Addr> {
    let mut out = os_default_gateways(lan);
    let o = lan.octets();
    out.push(Ipv4Addr::new(o[0], o[1], o[2], 1));
    out.push(Ipv4Addr::new(o[0], o[1], o[2], 254));
    let mut seen = Vec::new();
    out.retain(|g| {
        let keep = *g != lan && !g.is_unspecified() && !g.is_loopback() && !seen.contains(g);
        seen.push(*g);
        keep
    });
    out.truncate(4);
    out
}

#[cfg(windows)]
fn os_default_gateways(lan: Ipv4Addr) -> Vec<Ipv4Addr> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // System32's route.exe by its full path: a bare "route" is looked for
    // in the game's own folder first. Nothing from the network is in the
    // command line.
    let route = std::env::var_os("SystemRoot")
        .map(|r| std::path::PathBuf::from(r).join("System32").join("route.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "route".into());
    std::process::Command::new(route)
        .args(["print", "-4"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| parse_route_print(&String::from_utf8_lossy(&o.stdout), lan))
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn os_default_gateways(_lan: Ipv4Addr) -> Vec<Ipv4Addr> {
    std::fs::read_to_string("/proc/net/route")
        .map(|s| parse_proc_net_route(&s))
        .unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn os_default_gateways(_lan: Ipv4Addr) -> Vec<Ipv4Addr> {
    std::process::Command::new("route")
        .args(["-n", "get", "default"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout).lines().find_map(|l| {
                let v = l.trim().strip_prefix("gateway:")?;
                v.trim().parse().ok()
            })
        })
        .into_iter()
        .collect()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn os_default_gateways(_lan: Ipv4Addr) -> Vec<Ipv4Addr> {
    Vec::new()
}

/// Default-route gateways from Windows `route print -4` output, those on
/// the `lan` interface first, then by metric. Lines look like
/// `0.0.0.0  0.0.0.0  192.168.1.1  192.168.1.20  25`; only the numbers are
/// read, so the language of the headings does not matter.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_route_print(text: &str, lan: Ipv4Addr) -> Vec<Ipv4Addr> {
    let mut routes: Vec<(bool, u32, Ipv4Addr)> = Vec::new();
    for line in text.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() != 5 || t[0] != "0.0.0.0" || t[1] != "0.0.0.0" {
            continue;
        }
        let (Ok(gw), Ok(iface), Ok(metric)) = (
            t[2].parse::<Ipv4Addr>(),
            t[3].parse::<Ipv4Addr>(),
            t[4].parse::<u32>(),
        ) else {
            continue;
        };
        routes.push((iface != lan, metric, gw));
    }
    routes.sort();
    routes.into_iter().map(|r| r.2).collect()
}

/// Default-route gateways from Linux `/proc/net/route`: destination 0 with
/// the gateway flag; addresses are hex in the machine's byte order.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_net_route(text: &str) -> Vec<Ipv4Addr> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let t: Vec<&str> = line.split_whitespace().collect();
            let dest = u32::from_str_radix(t.get(1)?, 16).ok()?;
            let gw = u32::from_str_radix(t.get(2)?, 16).ok()?;
            let flags = u32::from_str_radix(t.get(3)?, 16).ok()?;
            (dest == 0 && flags & 2 != 0 && gw != 0).then(|| Ipv4Addr::from(gw.to_ne_bytes()))
        })
        .collect()
}

// ---------------------------------------------------------- NAT-PMP / PCP

/// One UDP socket per gateway, bound to our LAN address and connected to
/// the gateway, so replies are matched to it and an "unreachable" from one
/// drops only that one.
fn open_gateways(
    local: Ipv4Addr,
    gateways: &[SocketAddrV4],
) -> Option<Vec<(SocketAddrV4, UdpSocket)>> {
    let socks: Vec<_> = gateways
        .iter()
        .filter_map(|g| {
            let s = UdpSocket::bind((local, 0)).ok()?;
            s.connect(g).ok()?;
            s.set_nonblocking(true).ok()?;
            Some((*g, s))
        })
        .collect();
    (!socks.is_empty()).then_some(socks)
}

/// Sends `req` to every gateway up to [`NATPMP_SENDS`] times,
/// [`NATPMP_WAIT`] apart, and returns the first reply `accept` likes.
fn exchange(
    socks: &mut Vec<(SocketAddrV4, UdpSocket)>,
    req: &[u8],
    deadline: Instant,
    accept: impl Fn(&[u8]) -> bool,
) -> Option<(SocketAddrV4, Vec<u8>)> {
    let mut sends = 0;
    let mut next = Instant::now();
    let mut buf = [0u8; 1100];
    loop {
        let now = Instant::now();
        if socks.is_empty() || now >= deadline {
            return None;
        }
        if now >= next {
            if sends == NATPMP_SENDS {
                return None;
            }
            for (_, s) in socks.iter() {
                let _ = s.send(req);
            }
            sends += 1;
            next = now + NATPMP_WAIT;
        }
        let mut i = 0;
        while i < socks.len() {
            match socks[i].1.recv(&mut buf) {
                Ok(n) if accept(&buf[..n]) => return Some((socks[i].0, buf[..n].to_vec())),
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
                    ) =>
                {
                    // Nothing listens there.
                    socks.remove(i);
                    continue;
                }
                Err(_) => {}
            }
            i += 1;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// NAT-PMP "what is your public address" request.
const NATPMP_EXTERNAL_REQUEST: [u8; 2] = [0, 0];

/// What a gateway said to the external-address request.
#[derive(Debug, PartialEq, Eq)]
enum PmpExternal {
    Address(Ipv4Addr),
    /// A NAT-PMP error result code.
    Refused(u16),
    /// A PCP server: it only speaks version 2.
    WantsPcp,
}

fn parse_natpmp_external(r: &[u8]) -> Option<PmpExternal> {
    if r.len() >= 4 && r[0] == 2 {
        return Some(PmpExternal::WantsPcp);
    }
    if r.len() < 12 || r[0] != 0 || r[1] != 128 {
        return None;
    }
    let result = u16::from_be_bytes([r[2], r[3]]);
    if result != 0 {
        return Some(PmpExternal::Refused(result));
    }
    Some(PmpExternal::Address(Ipv4Addr::new(
        r[8], r[9], r[10], r[11],
    )))
}

/// NAT-PMP UDP map request; lifetime 0 (and external port 0) removes it.
fn natpmp_map_request(internal: u16, external: u16, lifetime: u32) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[1] = 1; // map UDP
    b[4..6].copy_from_slice(&internal.to_be_bytes());
    b[6..8].copy_from_slice(&external.to_be_bytes());
    b[8..12].copy_from_slice(&lifetime.to_be_bytes());
    b
}

/// A NAT-PMP map reply for `internal`: Ok((external port, lifetime)) or
/// Err(result code).
fn parse_natpmp_map(r: &[u8], internal: u16) -> Option<Result<(u16, u32), u16>> {
    if r.len() < 16 || r[0] != 0 || r[1] != 129 {
        return None;
    }
    if u16::from_be_bytes([r[8], r[9]]) != internal {
        return None;
    }
    let result = u16::from_be_bytes([r[2], r[3]]);
    if result != 0 {
        return Some(Err(result));
    }
    let ext = u16::from_be_bytes([r[10], r[11]]);
    let life = u32::from_be_bytes([r[12], r[13], r[14], r[15]]);
    Some(Ok((ext, life)))
}

fn natpmp_reason(code: u16) -> String {
    match code {
        1 => "the router does not speak this NAT-PMP version".into(),
        2 => "the router has port mapping turned off".into(),
        3 => "the router is not connected to the internet".into(),
        4 => "the router has no ports left".into(),
        5 => "the router cannot map ports this way".into(),
        n => format!("the router refused (code {n})"),
    }
}

/// An IPv4 address as PCP writes it: the IPv4-mapped IPv6 form.
fn v4_mapped(ip: Ipv4Addr) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[10] = 0xFF;
    b[11] = 0xFF;
    b[12..16].copy_from_slice(&ip.octets());
    b
}

/// PCP MAP request (60 bytes) for UDP to `local`. Lifetime 0 removes it.
fn pcp_map_request(
    local: SocketAddrV4,
    external: u16,
    lifetime: u32,
    nonce: &[u8; 12],
) -> [u8; 60] {
    let mut b = [0u8; 60];
    b[0] = 2; // version
    b[1] = 1; // request, MAP
    b[4..8].copy_from_slice(&lifetime.to_be_bytes());
    b[8..24].copy_from_slice(&v4_mapped(*local.ip()));
    b[24..36].copy_from_slice(nonce);
    b[36] = 17; // UDP
    b[40..42].copy_from_slice(&local.port().to_be_bytes());
    b[42..44].copy_from_slice(&external.to_be_bytes());
    b[44..60].copy_from_slice(&v4_mapped(Ipv4Addr::UNSPECIFIED));
    b
}

/// A PCP MAP reply carrying `nonce`: Ok((external, lifetime)) or
/// Err(result code).
fn parse_pcp_map(r: &[u8], nonce: &[u8; 12]) -> Option<Result<(SocketAddrV4, u32), u8>> {
    if r.len() < 60 || r[0] != 2 || r[1] != 0x81 || &r[24..36] != nonce {
        return None;
    }
    if r[3] != 0 {
        return Some(Err(r[3]));
    }
    let life = u32::from_be_bytes([r[4], r[5], r[6], r[7]]);
    let port = u16::from_be_bytes([r[42], r[43]]);
    let ip = Ipv4Addr::new(r[56], r[57], r[58], r[59]);
    Some(Ok((SocketAddrV4::new(ip, port), life)))
}

/// NAT-PMP, or PCP when the gateway asks for it, with each gateway in
/// `gateways` asked at once.
fn natpmp_map(
    local: SocketAddrV4,
    gateways: &[SocketAddrV4],
    lease: u32,
    deadline: Instant,
) -> Result<Mapping, String> {
    let mut socks = open_gateways(*local.ip(), gateways).ok_or("no gateway to ask")?;
    let (gateway, reply) = exchange(&mut socks, &NATPMP_EXTERNAL_REQUEST, deadline, |r| {
        parse_natpmp_external(r).is_some()
    })
    .ok_or("no answer from the router")?;
    socks.retain(|(g, _)| *g == gateway);
    match parse_natpmp_external(&reply) {
        Some(PmpExternal::Address(ip)) => {
            if !is_public(ip) {
                return Err(MSG_DOUBLE_NAT.into());
            }
            let req = natpmp_map_request(local.port(), local.port(), lease);
            let (_, r) = exchange(&mut socks, &req, deadline, |r| {
                parse_natpmp_map(r, local.port()).is_some()
            })
            .ok_or("the router did not answer the map request")?;
            match parse_natpmp_map(&r, local.port()) {
                Some(Ok((port, life))) => Ok(Mapping {
                    external: SocketAddrV4::new(ip, port),
                    method: "NAT-PMP",
                    lease_secs: life,
                    how: How::NatPmp { gateway, local },
                }),
                Some(Err(code)) => Err(natpmp_reason(code)),
                None => Err("the router's answer could not be read".into()),
            }
        }
        Some(PmpExternal::Refused(code)) => Err(natpmp_reason(code)),
        Some(PmpExternal::WantsPcp) => {
            let mut nonce = [0u8; 12];
            getrandom::getrandom(&mut nonce).map_err(|e| e.to_string())?;
            let req = pcp_map_request(local, local.port(), lease, &nonce);
            let (_, r) = exchange(&mut socks, &req, deadline, |r| {
                parse_pcp_map(r, &nonce).is_some()
            })
            .ok_or("the router did not answer the PCP request")?;
            match parse_pcp_map(&r, &nonce) {
                Some(Ok((external, life))) => {
                    let m = Mapping {
                        external,
                        method: "PCP",
                        lease_secs: life,
                        how: How::Pcp {
                            gateway,
                            local,
                            nonce,
                        },
                    };
                    if !is_public(*external.ip()) {
                        m.remove();
                        return Err(MSG_DOUBLE_NAT.into());
                    }
                    Ok(m)
                }
                Some(Err(2)) => Err("the router has port mapping turned off".into()),
                Some(Err(code)) => Err(format!("the router refused (PCP code {code})")),
                None => Err("the router's answer could not be read".into()),
            }
        }
        None => Err("the router's answer could not be read".into()),
    }
}

// ------------------------------------------------------------------- UPnP

/// The parts of an SSDP search answer we use.
#[derive(Debug, PartialEq, Eq)]
struct SsdpReply {
    location: String,
    st: String,
    server: String,
}

fn ssdp_search(st: &str) -> String {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n"
    )
}

/// Reads an SSDP answer: `HTTP/1.1 200 OK` and headers, of which LOCATION
/// (an http URL) is required and ST must name an internet gateway.
fn parse_ssdp(text: &str) -> Option<SsdpReply> {
    let mut lines = text.lines();
    let status = lines.next()?;
    if !status.starts_with("HTTP/") || status.split_whitespace().nth(1) != Some("200") {
        return None;
    }
    let mut r = SsdpReply {
        location: String::new(),
        st: String::new(),
        server: String::new(),
    };
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim().to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "location" => r.location = v,
            "st" => r.st = v,
            "server" => r.server = v,
            _ => {}
        }
    }
    let gateway = [
        "WANIPConnection:",
        "WANPPPConnection:",
        "InternetGatewayDevice:",
    ]
    .iter()
    .any(|t| r.st.contains(t));
    (gateway && r.location.to_ascii_lowercase().starts_with("http://")).then_some(r)
}

/// The most routers whose answers are kept from one search.
const MAX_ROUTERS: usize = 4;

/// True if an SSDP answer's LOCATION is on the device that sent it: a
/// device may only point us at itself.
fn location_is_on(location: &str, from: IpAddr) -> bool {
    parse_http_url(location)
        .and_then(|(host, _, _)| host.parse::<Ipv4Addr>().ok())
        .is_some_and(|ip| IpAddr::V4(ip) == from)
}

/// Searches the LAN for internet gateways. Returns their answers, waiting
/// a little after the first in case there are more.
fn ssdp_discover(local: Ipv4Addr, deadline: Instant) -> Result<Vec<SsdpReply>, String> {
    let s = UdpSocket::bind((local, 0)).map_err(|e| e.to_string())?;
    let _ = s.set_multicast_ttl_v4(2);
    s.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut found: Vec<SsdpReply> = Vec::new();
    let mut first_at: Option<Instant> = None;
    let mut next_send = Instant::now();
    let mut buf = [0u8; 2048];
    loop {
        let now = Instant::now();
        if now >= deadline || first_at.is_some_and(|t| now >= t + SSDP_GRACE) {
            break;
        }
        if found.is_empty() && now >= next_send {
            for st in SEARCH_TARGETS {
                let _ = s.send_to(ssdp_search(st).as_bytes(), SSDP_ADDR);
            }
            next_send = now + SSDP_RESEND;
        }
        match s.recv_from(&mut buf) {
            Ok((n, from)) => {
                let reply = parse_ssdp(&String::from_utf8_lossy(&buf[..n]))
                    .filter(|r| location_is_on(&r.location, from.ip()));
                if let Some(r) = reply {
                    if found.len() < MAX_ROUTERS && !found.iter().any(|f| f.location == r.location) {
                        found.push(r);
                        first_at.get_or_insert(now);
                    }
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    if found.is_empty() {
        Err("no router answered the search".into())
    } else {
        Ok(found)
    }
}

fn upnp_map(local: SocketAddrV4, lease: u32, deadline: Instant) -> Result<Mapping, String> {
    let routers = ssdp_discover(*local.ip(), deadline)?;
    let mut last = String::new();
    for r in routers {
        match map_via_location(&r.location, local, lease, deadline) {
            Ok(m) => return Ok(m),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The WAN connection services in a device description, as (service
/// type, absolute control URL); IP connections before PPP ones.
fn wan_services(desc: &str, location: &str) -> Vec<(String, String)> {
    let base = element(desc, "URLBase")
        .map(unescape)
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| location.to_string());
    let mut out: Vec<(bool, String, String)> = Vec::new();
    for svc in elements(desc, "service") {
        let (Some(ty), Some(ctl)) = (element(svc, "serviceType"), element(svc, "controlURL"))
        else {
            continue;
        };
        let ty = unescape(ty);
        let ip = ty.contains(":service:WANIPConnection:");
        if !ip && !ty.contains(":service:WANPPPConnection:") {
            continue;
        }
        let ctl = unescape(ctl);
        if ctl.is_empty() {
            continue;
        }
        out.push((!ip, ty, join_url(&base, &ctl)));
    }
    out.sort_by_key(|o| o.0);
    out.into_iter().map(|(_, t, c)| (t, c)).collect()
}

/// Fetches the description at `location`, then maps the port through the
/// first WAN connection service that works.
fn map_via_location(
    location: &str,
    local: SocketAddrV4,
    lease: u32,
    deadline: Instant,
) -> Result<Mapping, String> {
    let (status, body) = http(location, "GET", &[], b"", deadline)?;
    if status != 200 {
        return Err(format!("the router's description gave HTTP {status}"));
    }
    let desc = String::from_utf8_lossy(&body);
    let mut services = wan_services(&desc, location);
    // Control calls go only to the device that gave the description.
    let host = parse_http_url(location).map(|u| u.0);
    services.retain(|(_, ctl)| parse_http_url(ctl).map(|u| u.0) == host);
    if services.is_empty() {
        return Err("the router has no WAN connection service".into());
    }
    let mut last = String::new();
    for (service, control_url) in services {
        match map_on_service(&control_url, &service, local, lease, deadline) {
            Ok(m) => return Ok(m),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The public address a WAN connection service reports.
fn external_ip(control_url: &str, service: &str, deadline: Instant) -> Result<Ipv4Addr, String> {
    let r = soap(control_url, service, "GetExternalIPAddress", &[], deadline)
        .map_err(|f| f.to_string())?;
    element(&r, "NewExternalIPAddress")
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| "the router did not say its internet address".into())
}

fn map_on_service(
    control_url: &str,
    service: &str,
    local: SocketAddrV4,
    lease: u32,
    deadline: Instant,
) -> Result<Mapping, String> {
    let ip = external_ip(control_url, service, deadline)?;
    if !is_public(ip) {
        return Err(MSG_DOUBLE_NAT.into());
    }
    // Our own port first; if taken, a few random high ones.
    let mut ports = vec![local.port()];
    for _ in 0..3 {
        let mut b = [0u8; 2];
        if getrandom::getrandom(&mut b).is_ok() {
            ports.push(49152 + u16::from_be_bytes(b) % 16384);
        }
    }
    let mut lease = lease;
    let mut last = String::from("the router refused every port");
    for port in ports {
        loop {
            let args = [
                ("NewRemoteHost", String::new()),
                ("NewExternalPort", port.to_string()),
                ("NewProtocol", "UDP".into()),
                ("NewInternalPort", local.port().to_string()),
                ("NewInternalClient", local.ip().to_string()),
                ("NewEnabled", "1".into()),
                ("NewPortMappingDescription", DESCRIPTION.into()),
                ("NewLeaseDuration", lease.to_string()),
            ];
            match soap(control_url, service, "AddPortMapping", &args, deadline) {
                Ok(_) => {
                    return Ok(Mapping {
                        external: SocketAddrV4::new(ip, port),
                        method: "UPnP",
                        lease_secs: lease,
                        how: How::Upnp {
                            control_url: control_url.into(),
                            service: service.into(),
                            external_port: port,
                        },
                    })
                }
                // OnlyPermanentLeasesSupported: ask again without a lease.
                Err(f) if f.code == Some(725) && lease != 0 => lease = 0,
                // ConflictInMappingEntry: someone has that port.
                Err(f) if f.code == Some(718) => {
                    last = f.to_string();
                    break;
                }
                Err(f) => return Err(f.to_string()),
            }
        }
    }
    Err(last)
}

/// A SOAP call that failed: the UPnP error code when the router gave one.
#[derive(Debug)]
struct SoapFault {
    code: Option<u32>,
    text: String,
}

impl std::fmt::Display for SoapFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.code {
            Some(c) => write!(f, "the router refused: {} ({c})", self.text),
            None => f.write_str(&self.text),
        }
    }
}

fn soap_envelope(service: &str, action: &str, args: &[(&str, String)]) -> String {
    let mut inner = String::new();
    for (k, v) in args {
        inner.push_str(&format!("<{k}>{}</{k}>", escape(v)));
    }
    format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{service}\">{inner}</u:{action}></s:Body></s:Envelope>\r\n"
    )
}

/// Reads a SOAP fault body: the UPnP errorCode and errorDescription.
fn parse_soap_fault(status: u16, body: &str) -> SoapFault {
    let code = element(body, "errorCode").and_then(|c| c.trim().parse().ok());
    let text = element(body, "errorDescription")
        .map(unescape)
        .unwrap_or_else(|| format!("HTTP {status}"));
    SoapFault { code, text }
}

/// Calls `action` on a UPnP service; the response body on success.
fn soap(
    control_url: &str,
    service: &str,
    action: &str,
    args: &[(&str, String)],
    deadline: Instant,
) -> Result<String, SoapFault> {
    let body = soap_envelope(service, action, args);
    let action_header = format!("\"{service}#{action}\"");
    let headers = [
        ("Content-Type", "text/xml; charset=\"utf-8\""),
        ("SOAPAction", action_header.as_str()),
    ];
    let (status, resp) = http(control_url, "POST", &headers, body.as_bytes(), deadline)
        .map_err(|text| SoapFault { code: None, text })?;
    let resp = String::from_utf8_lossy(&resp).into_owned();
    if status == 200 {
        Ok(resp)
    } else {
        Err(parse_soap_fault(status, &resp))
    }
}

// ------------------------------------------------------------------- HTTP

/// An `http://host[:port]/path` URL split up. Other schemes are refused.
fn parse_http_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if hostport.is_empty() || hostport.starts_with('[') || hostport.contains('@') {
        return None;
    }
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (hostport, 80),
    };
    Some((host.to_string(), port, path.to_string()))
}

/// `rel` made absolute against `base` (both from a device description).
fn join_url(base: &str, rel: &str) -> String {
    if rel.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://")) {
        return rel.to_string();
    }
    let Some((host, port, path)) = parse_http_url(base) else {
        return rel.to_string();
    };
    let root = format!("http://{host}:{port}");
    if rel.starts_with('/') {
        return format!("{root}{rel}");
    }
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let dir = if dir.is_empty() { "/" } else { dir };
    format!("{root}{dir}{rel}")
}

/// Decodes a chunked body. `None` while the last chunk has not arrived.
fn decode_chunked(mut data: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = find(data, b"\r\n") else {
            return Ok(None);
        };
        let line = std::str::from_utf8(&data[..eol]).map_err(|_| "a bad chunk header")?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        if size_text.is_empty() || size_text.len() > 8 {
            return Err("a bad chunk size".into());
        }
        let size = usize::from_str_radix(size_text, 16).map_err(|_| "a bad chunk size")?;
        data = &data[eol + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        if out.len() + size > MAX_HTTP {
            return Err("the answer is too big".into());
        }
        if data.len() < size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Reads an HTTP/1.x response from what has arrived so far. `eof` says
/// the connection has closed. `None` means "not complete yet".
fn parse_http_response(data: &[u8], eof: bool) -> Result<Option<(u16, Vec<u8>)>, String> {
    let Some(end) = find(data, b"\r\n\r\n") else {
        return if eof {
            Err("the router's answer was cut short".into())
        } else {
            Ok(None)
        };
    };
    let head = String::from_utf8_lossy(&data[..end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let (Some(version), Some(code)) = (parts.next(), parts.next()) else {
        return Err("the router's answer is not HTTP".into());
    };
    if !version.starts_with("HTTP/1.") {
        return Err("the router's answer is not HTTP".into());
    }
    let status: u16 = code
        .parse()
        .map_err(|_| "the router's answer is not HTTP")?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        if k == "content-length" {
            length = Some(v.parse().map_err(|_| "a bad Content-Length")?);
        } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let body = &data[end + 4..];
    if chunked {
        return match decode_chunked(body)? {
            Some(b) => Ok(Some((status, b))),
            None if eof => Err("the router's answer was cut short".into()),
            None => Ok(None),
        };
    }
    match length {
        Some(n) if n > MAX_HTTP => Err("the answer is too big".into()),
        Some(n) if body.len() >= n => Ok(Some((status, body[..n].to_vec()))),
        Some(_) if eof => Err("the router's answer was cut short".into()),
        Some(_) => Ok(None),
        None if eof => Ok(Some((status, body.to_vec()))),
        None => Ok(None),
    }
}

/// One HTTP/1.1 request over a fresh connection, within `deadline`.
fn http(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    deadline: Instant,
) -> Result<(u16, Vec<u8>), String> {
    let (host, port, path) =
        parse_http_url(url).ok_or_else(|| format!("not an http URL: {url}"))?;
    // Only an address, never a name: a name would be looked up in DNS,
    // which ignores the deadline and reaches past the LAN. Routers give
    // their address in these URLs.
    let ip: Ipv4Addr = host.parse().map_err(|_| format!("not an IPv4 address: {host}"))?;
    let addr = SocketAddr::from((ip, port));
    let timed_out = || "the router stopped answering".to_string();
    let mut stream = TcpStream::connect_timeout(&addr, left(deadline).ok_or_else(timed_out)?)
        .map_err(|e| format!("could not reach the router: {e}"))?;
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if method != "GET" {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    let mut out = req.into_bytes();
    out.extend_from_slice(body);
    stream
        .set_write_timeout(Some(left(deadline).ok_or_else(timed_out)?))
        .map_err(|e| e.to_string())?;
    stream.write_all(&out).map_err(|e| e.to_string())?;

    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        stream
            .set_read_timeout(Some(left(deadline).ok_or_else(timed_out)?))
            .map_err(|e| e.to_string())?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(timed_out())
            }
            Err(e) => return Err(e.to_string()),
        };
        data.extend_from_slice(&chunk[..n]);
        if data.len() > MAX_HTTP + 16 * 1024 {
            return Err("the answer is too big".into());
        }
        if let Some(r) = parse_http_response(&data, n == 0)? {
            return Ok(r);
        }
    }
}

// -------------------------------------------------------------------- XML

/// The inner text of every `<name ...>...</name>` element, ignoring any
/// namespace prefix and letter case. Same-named elements must not nest.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(lt) = xml[at..].find('<').map(|i| at + i) {
        let Some(gt) = xml[lt..].find('>').map(|i| lt + i) else {
            break;
        };
        at = gt + 1;
        let tag = &xml[lt + 1..gt];
        if tag.starts_with(['/', '?', '!']) || !local_name_is(tag, name) {
            continue;
        }
        if tag.ends_with('/') {
            out.push("");
            continue;
        }
        // Find the matching close tag. If there is none, no later opening
        // tag has one either: stop, rather than scan the rest again for
        // each of them.
        let mut search = at;
        let mut closed = false;
        while let Some(c) = xml[search..].find("</").map(|i| search + i) {
            let Some(cgt) = xml[c..].find('>').map(|i| c + i) else {
                return out;
            };
            if local_name_is(&xml[c + 2..cgt], name) {
                out.push(&xml[at..c]);
                at = cgt + 1;
                closed = true;
                break;
            }
            search = cgt + 1;
        }
        if !closed {
            return out;
        }
    }
    out
}

/// True if a tag's text (after `<` or `</`) names `name`, prefix ignored.
fn local_name_is(tag: &str, name: &str) -> bool {
    let full = tag
        .split(|c: char| c.is_whitespace() || c == '/')
        .next()
        .unwrap_or("");
    let local = full.rsplit(':').next().unwrap_or("");
    local.eq_ignore_ascii_case(name)
}

/// The trimmed inner text of the first `name` element.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    elements(xml, name).first().map(|s| s.trim())
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    // ----------------------------------------------------------- samples

    /// A description like a typical home router's (miniupnpd style): the
    /// WAN connection service sits two devices deep, after others.
    const ROUTER_DESC: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
  <specVersion><major>1</major><minor>0</minor></specVersion>
  <device>
    <deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
    <friendlyName>Home Router</friendlyName>
    <manufacturer>Example Networks</manufacturer>
    <modelName>XR-500</modelName>
    <serviceList>
      <service>
        <serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType>
        <serviceId>urn:upnp-org:serviceId:L3Forwarding1</serviceId>
        <controlURL>/ctl/L3F</controlURL>
        <eventSubURL>/evt/L3F</eventSubURL>
        <SCPDURL>/L3F.xml</SCPDURL>
      </service>
    </serviceList>
    <deviceList>
      <device>
        <deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
        <serviceList>
          <service>
            <serviceType>urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1</serviceType>
            <serviceId>urn:upnp-org:serviceId:WANCommonIFC1</serviceId>
            <controlURL>/ctl/CmnIfCfg</controlURL>
            <eventSubURL>/evt/CmnIfCfg</eventSubURL>
            <SCPDURL>/WANCfg.xml</SCPDURL>
          </service>
        </serviceList>
        <deviceList>
          <device>
            <deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
            <serviceList>
              <service>
                <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
                <serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId>
                <controlURL>/ctl/IPConn</controlURL>
                <eventSubURL>/evt/IPConn</eventSubURL>
                <SCPDURL>/WANIPCn.xml</SCPDURL>
              </service>
            </serviceList>
          </device>
        </deviceList>
      </device>
    </deviceList>
    <presentationURL>http://192.168.1.1/</presentationURL>
  </device>
</root>
"#;

    /// A DSL router that lists PPP before IP, has a URLBase, relative
    /// control URLs and an escaped ampersand.
    const DSL_DESC: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
<URLBase>http://192.168.178.1:49000/</URLBase>
<device><serviceList>
<service><serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1</serviceType>
<controlURL>upnp/control/wanpppconn1</controlURL></service>
<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>
<controlURL>upnp/control?svc=ip&amp;n=1</controlURL></service>
</serviceList></device></root>"#;

    // ------------------------------------------------------- pure parts

    #[test]
    fn natpmp_packets() {
        assert_eq!(
            natpmp_map_request(50123, 50123, 3600),
            [0, 1, 0, 0, 0xC3, 0xCB, 0xC3, 0xCB, 0, 0, 0x0E, 0x10]
        );
        let ext = [0, 128, 0, 0, 0, 0, 0, 9, 203, 0, 113, 7];
        assert_eq!(
            parse_natpmp_external(&ext),
            Some(PmpExternal::Address(Ipv4Addr::new(203, 0, 113, 7)))
        );
        let mut refused = ext;
        refused[3] = 2;
        assert_eq!(
            parse_natpmp_external(&refused),
            Some(PmpExternal::Refused(2))
        );
        assert_eq!(
            parse_natpmp_external(&[2, 0x80, 0, 1]),
            Some(PmpExternal::WantsPcp)
        );
        assert_eq!(parse_natpmp_external(&ext[..11]), None);
        assert_eq!(
            parse_natpmp_external(&[0, 129, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4]),
            None
        );

        let map = [
            0, 129, 0, 0, 0, 0, 0, 9, 0xC3, 0xCB, 0xC3, 0xCC, 0, 0, 0x0E, 0x10,
        ];
        assert_eq!(parse_natpmp_map(&map, 50123), Some(Ok((50124, 3600))));
        assert_eq!(parse_natpmp_map(&map, 50000), None, "another port's answer");
        let mut bad = map;
        bad[3] = 4;
        assert_eq!(parse_natpmp_map(&bad, 50123), Some(Err(4)));
        assert_eq!(parse_natpmp_map(&map[..15], 50123), None);
    }

    #[test]
    fn pcp_packets() {
        let nonce = [7u8; 12];
        let local = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 50123);
        let r = pcp_map_request(local, 50123, 3600, &nonce);
        assert_eq!(&r[..4], &[2, 1, 0, 0]);
        assert_eq!(&r[4..8], &3600u32.to_be_bytes());
        assert_eq!(&r[8..24], &v4_mapped(*local.ip()));
        assert_eq!(&r[18..24], &[0xFF, 0xFF, 192, 168, 1, 20]);
        assert_eq!(&r[24..36], &nonce);
        assert_eq!(r[36], 17);
        assert_eq!(&r[40..44], &[0xC3, 0xCB, 0xC3, 0xCB]);

        let mut reply = [0u8; 60];
        reply[0] = 2;
        reply[1] = 0x81;
        reply[4..8].copy_from_slice(&1800u32.to_be_bytes());
        reply[24..36].copy_from_slice(&nonce);
        reply[36] = 17;
        reply[40..42].copy_from_slice(&50123u16.to_be_bytes());
        reply[42..44].copy_from_slice(&40000u16.to_be_bytes());
        reply[44..60].copy_from_slice(&v4_mapped(Ipv4Addr::new(203, 0, 113, 7)));
        assert_eq!(
            parse_pcp_map(&reply, &nonce),
            Some(Ok(("203.0.113.7:40000".parse().unwrap(), 1800)))
        );
        assert_eq!(
            parse_pcp_map(&reply, &[8; 12]),
            None,
            "another request's answer"
        );
        reply[3] = 2;
        assert_eq!(parse_pcp_map(&reply, &nonce), Some(Err(2)));
    }

    #[test]
    fn route_tables() {
        let windows = "\
===========================================================================
Interface List
 12...00 11 22 33 44 55 ......Intel(R) Ethernet Connection
===========================================================================

IPv4 Route Table
===========================================================================
Active Routes:
Network Destination        Netmask          Gateway       Interface  Metric
          0.0.0.0          0.0.0.0     10.8.0.1        10.8.0.6     50
          0.0.0.0          0.0.0.0      192.168.1.1    192.168.1.20     25
        127.0.0.0        255.0.0.0         On-link         127.0.0.1    331
      192.168.1.0    255.255.255.0         On-link      192.168.1.20    281
===========================================================================
Persistent Routes:
  Network Address          Netmask  Gateway Address  Metric
          0.0.0.0          0.0.0.0      192.168.9.9  Default
===========================================================================
";
        assert_eq!(
            parse_route_print(windows, Ipv4Addr::new(192, 168, 1, 20)),
            vec![Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(10, 8, 0, 1)]
        );
        let linux =
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                     eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
                     eth0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        let want = Ipv4Addr::from(0x0101_A8C0u32.to_ne_bytes());
        assert_eq!(parse_proc_net_route(linux), vec![want]);
        let g = gateways(Ipv4Addr::new(192, 168, 1, 1));
        assert!(
            !g.contains(&Ipv4Addr::new(192, 168, 1, 1)),
            "never ourselves"
        );
        assert!(g.contains(&Ipv4Addr::new(192, 168, 1, 254)));
    }

    #[test]
    fn ssdp_replies() {
        let ok = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\n\
                  ST: urn:schemas-upnp-org:service:WANIPConnection:1\r\n\
                  USN: uuid:1234::urn:schemas-upnp-org:service:WANIPConnection:1\r\n\
                  EXT:\r\nSERVER: Linux/4.4 UPnP/1.1 MiniUPnPd/2.2.1\r\n\
                  location: http://192.168.1.1:5000/rootDesc.xml\r\n\r\n";
        assert_eq!(
            parse_ssdp(ok),
            Some(SsdpReply {
                location: "http://192.168.1.1:5000/rootDesc.xml".into(),
                st: "urn:schemas-upnp-org:service:WANIPConnection:1".into(),
                server: "Linux/4.4 UPnP/1.1 MiniUPnPd/2.2.1".into(),
            })
        );
        let printer = ok.replace(
            "service:WANIPConnection:1\r\nUSN",
            "device:Printer:1\r\nUSN",
        );
        assert_eq!(parse_ssdp(&printer), None);
        assert_eq!(parse_ssdp(&ok.replace("200 OK", "404 Not Found")), None);
        assert_eq!(
            parse_ssdp(&ok.replace("location: http://", "location: https://")),
            None
        );
        assert_eq!(parse_ssdp("NOTIFY * HTTP/1.1\r\n\r\n"), None);
        assert!(ssdp_search(SEARCH_TARGETS[0])
            .contains("ST: urn:schemas-upnp-org:service:WANIPConnection:1\r\n"));
    }

    #[test]
    fn description_to_control_url() {
        let loc = "http://192.168.1.1:5000/rootDesc.xml";
        assert_eq!(
            wan_services(ROUTER_DESC, loc),
            vec![(
                "urn:schemas-upnp-org:service:WANIPConnection:1".to_string(),
                "http://192.168.1.1:5000/ctl/IPConn".to_string()
            )]
        );
        assert_eq!(element(ROUTER_DESC, "modelName"), Some("XR-500"));
        assert_eq!(
            wan_services(DSL_DESC, "http://192.168.178.1:49000/igddesc.xml"),
            vec![
                (
                    "urn:schemas-upnp-org:service:WANIPConnection:2".to_string(),
                    "http://192.168.178.1:49000/upnp/control?svc=ip&n=1".to_string()
                ),
                (
                    "urn:schemas-upnp-org:service:WANPPPConnection:1".to_string(),
                    "http://192.168.178.1:49000/upnp/control/wanpppconn1".to_string()
                ),
            ]
        );
        assert!(wan_services("<root><device></device></root>", loc).is_empty());
        assert!(
            wan_services("<service><serviceType>urn:x:service:WANIPConnection:1", loc).is_empty()
        );
    }

    #[test]
    fn urls() {
        assert_eq!(
            parse_http_url("HTTP://10.0.0.1:1900/a/b.xml"),
            Some(("10.0.0.1".into(), 1900, "/a/b.xml".into()))
        );
        assert_eq!(
            parse_http_url("http://router.lan"),
            Some(("router.lan".into(), 80, "/".into()))
        );
        assert_eq!(parse_http_url("https://10.0.0.1/"), None);
        assert_eq!(parse_http_url("http://[fe80::1]:80/"), None);
        assert_eq!(parse_http_url("http://10.0.0.1:notaport/"), None);
        assert_eq!(parse_http_url("http:/"), None);
        let base = "http://10.0.0.1:5000/dev/desc.xml";
        assert_eq!(join_url(base, "/ctl"), "http://10.0.0.1:5000/ctl");
        assert_eq!(join_url(base, "ctl"), "http://10.0.0.1:5000/dev/ctl");
        assert_eq!(
            join_url("http://10.0.0.1:5000", "ctl"),
            "http://10.0.0.1:5000/ctl"
        );
        assert_eq!(join_url(base, "http://10.0.0.2/x"), "http://10.0.0.2/x");
    }

    /// A control URL from the router's description whose seventh byte is
    /// inside a multi-byte character: `rel[..7]` panicked.
    #[test]
    fn control_url_with_multibyte_text() {
        let base = "http://10.0.0.1:5000/dev/desc.xml";
        assert_eq!(join_url(base, "ctl/ééé"), "http://10.0.0.1:5000/dev/ctl/ééé");
        assert_eq!(join_url(base, "ééééé"), "http://10.0.0.1:5000/dev/ééééé");
        let desc = "<service><serviceType>urn:x:service:WANIPConnection:1</serviceType>\
                    <controlURL>/ééé</controlURL></service>\
                    <service><serviceType>urn:x:service:WANIPConnection:1</serviceType>\
                    <controlURL>中中中</controlURL></service>";
        assert_eq!(wan_services(desc, base).len(), 2);
    }

    /// Many opening tags and no closing one: each opening tag scanned the
    /// rest of the document for its close (quadratic: minutes of CPU for
    /// a description of the largest size read).
    #[test]
    fn unclosed_tags_are_read_in_linear_time() {
        let n = (MAX_HTTP / 13) - 10;
        let desc = format!("{}{}", "<service>".repeat(n), "</a>".repeat(n));
        assert!(desc.len() <= MAX_HTTP);
        let start = Instant::now();
        assert!(wan_services(&desc, "http://10.0.0.1/").is_empty());
        assert!(elements(&desc, "service").is_empty());
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    }

    #[test]
    fn soap_responses() {
        let ok = r#"<?xml version="1.0"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:GetExternalIPAddressResponse xmlns:u="urn:schemas-upnp-org:service:WANIPConnection:1"><NewExternalIPAddress>203.0.113.9</NewExternalIPAddress></u:GetExternalIPAddressResponse></s:Body></s:Envelope>"#;
        assert_eq!(element(ok, "NewExternalIPAddress"), Some("203.0.113.9"));
        let fault = r#"<?xml version="1.0"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns="urn:schemas-upnp-org:control-1-0"><errorCode>718</errorCode><errorDescription>ConflictInMappingEntry</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>"#;
        let f = parse_soap_fault(500, fault);
        assert_eq!(f.code, Some(718));
        assert_eq!(f.text, "ConflictInMappingEntry");
        let f = parse_soap_fault(500, "");
        assert_eq!((f.code, f.text.as_str()), (None, "HTTP 500"));
        let env = soap_envelope(
            "urn:schemas-upnp-org:service:WANIPConnection:1",
            "AddPortMapping",
            &[("NewPortMappingDescription", "A & B".into())],
        );
        assert!(env.contains(
            "<u:AddPortMapping xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">"
        ));
        assert!(env.contains("<NewPortMappingDescription>A &amp; B</NewPortMappingDescription>"));
        // Self-closing and prefixed tags, and a missing close.
        assert_eq!(elements("<a/><x:a>1</x:a>", "a"), vec!["", "1"]);
        assert!(elements("<a>never closed", "a").is_empty());
        assert_eq!(elements("<ab>no</ab><a >yes</a>", "a"), vec!["yes"]);
    }

    #[test]
    fn http_responses() {
        let cl = b"HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: 5\r\n\r\nhello";
        assert_eq!(
            parse_http_response(cl, false),
            Ok(Some((200, b"hello".to_vec())))
        );
        assert_eq!(parse_http_response(&cl[..cl.len() - 1], false), Ok(None));
        assert!(parse_http_response(&cl[..cl.len() - 1], true).is_err());
        assert_eq!(parse_http_response(&cl[..20], false), Ok(None));

        let chunked = b"HTTP/1.1 500 Internal Server Error\r\ntransfer-encoding: Chunked\r\n\r\n\
                        4\r\nWiki\r\n6;ext=1\r\npedia \r\nE\r\nin \r\n\r\nchunks.\r\n0\r\n\r\n";
        assert_eq!(
            parse_http_response(chunked, false),
            Ok(Some((500, b"Wikipedia in \r\n\r\nchunks.".to_vec())))
        );
        assert_eq!(
            parse_http_response(&chunked[..chunked.len() - 7], false),
            Ok(None)
        );
        assert!(parse_http_response(&chunked[..chunked.len() - 7], true).is_err());

        let close = b"HTTP/1.0 200 OK\r\nServer: x\r\n\r\nall of it";
        assert_eq!(parse_http_response(close, false), Ok(None));
        assert_eq!(
            parse_http_response(close, true),
            Ok(Some((200, b"all of it".to_vec())))
        );

        assert!(parse_http_response(b"SSH-2.0-x\r\n\r\n", true).is_err());
        assert!(parse_http_response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n",
            false
        )
        .is_err());
        assert!(decode_chunked(b"zz\r\n").is_err());
        assert!(
            decode_chunked(b"123456789\r\n").is_err(),
            "a size too long to read"
        );
        assert!(decode_chunked(b"FFFFFF\r\n").is_err(), "a chunk too big");
    }

    #[test]
    fn public_addresses() {
        assert!(is_public(Ipv4Addr::new(203, 0, 113, 9)));
        assert!(is_public(Ipv4Addr::new(8, 8, 8, 8)));
        for ip in [
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.1",
            "127.0.0.1",
            "169.254.1.1",
            "0.0.0.0",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_public(Ipv4Addr::new(100, 128, 0, 1)));
    }

    #[test]
    fn mapping_can_cross_threads() {
        fn send<T: Send + 'static>() {}
        send::<Mapping>();
    }

    // ------------------------------------------------- fake UPnP router

    /// What the fake router was asked: (SOAPAction or "GET path", body).
    type Seen = Vec<(String, String)>;

    /// A tiny HTTP server on 127.0.0.1 playing a UPnP router: serves
    /// [`ROUTER_DESC`] chunked, says `external_ip`, and refuses the first
    /// AddPortMapping with 718 when `conflict` is set. Stops after
    /// `requests` requests or 10 seconds.
    fn fake_router(
        external_ip: &'static str,
        conflict: bool,
        requests: usize,
    ) -> (String, mpsc::Receiver<Seen>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let location = format!("http://{}/rootDesc.xml", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut seen: Seen = Vec::new();
            let mut conflict = conflict;
            let end = Instant::now() + Duration::from_secs(10);
            while seen.len() < requests && Instant::now() < end {
                let (mut s, _) = match listener.accept() {
                    Ok(c) => c,
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                };
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut data = Vec::new();
                let mut b = [0u8; 1024];
                let (head, body) = loop {
                    let n = s.read(&mut b).unwrap();
                    data.extend_from_slice(&b[..n]);
                    if let Some(e) = find(&data, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..e]).into_owned();
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("Content-Length: "))
                            .map_or(0, |v| v.trim().parse().unwrap());
                        while data.len() < e + 4 + len {
                            let n = s.read(&mut b).unwrap();
                            data.extend_from_slice(&b[..n]);
                        }
                        break (
                            head,
                            String::from_utf8_lossy(&data[e + 4..e + 4 + len]).into_owned(),
                        );
                    }
                };
                let first = head.lines().next().unwrap().to_string();
                let action = head
                    .lines()
                    .find_map(|l| l.strip_prefix("SOAPAction: "))
                    .map(|a| a.trim_matches('"').rsplit('#').next().unwrap().to_string());
                let reply = match action.as_deref() {
                    None => {
                        assert_eq!(first, "GET /rootDesc.xml HTTP/1.1");
                        let (a, b) = ROUTER_DESC.split_at(ROUTER_DESC.len() / 3);
                        let (b, c) = b.split_at(b.len() / 2);
                        let mut r = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nTransfer-Encoding: chunked\r\n\r\n");
                        for part in [a, b, c] {
                            r.push_str(&format!("{:x}\r\n{part}\r\n", part.len()));
                        }
                        r.push_str("0\r\n\r\n");
                        r
                    }
                    Some(act) => {
                        assert_eq!(first, "POST /ctl/IPConn HTTP/1.1");
                        let (status, inner) = match act {
                            "GetExternalIPAddress" => (
                                "200 OK",
                                format!("<u:GetExternalIPAddressResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"><NewExternalIPAddress>{external_ip}</NewExternalIPAddress></u:GetExternalIPAddressResponse>"),
                            ),
                            "AddPortMapping" if conflict => {
                                conflict = false;
                                (
                                    "500 Internal Server Error",
                                    "<s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>718</errorCode><errorDescription>ConflictInMappingEntry</errorDescription></UPnPError></detail></s:Fault>".to_string(),
                                )
                            }
                            other => ("200 OK", format!("<u:{other}Response xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"></u:{other}Response>")),
                        };
                        let xml = format!("<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>{inner}</s:Body></s:Envelope>");
                        format!("HTTP/1.1 {status}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nContent-Length: {}\r\n\r\n{xml}", xml.len())
                    }
                };
                s.write_all(reply.as_bytes()).unwrap();
                seen.push((action.unwrap_or(first), body));
            }
            let _ = tx.send(seen);
        });
        (location, rx)
    }

    fn arg<'a>(body: &'a str, name: &str) -> &'a str {
        element(body, name).unwrap_or_else(|| panic!("no {name} in {body}"))
    }

    /// The whole UPnP path over real HTTP on loopback: description
    /// (chunked), GetExternalIPAddress, AddPortMapping refused once for a
    /// conflict and retried on another port, then DeletePortMapping.
    #[test]
    fn upnp_end_to_end_against_a_fake_router() {
        let (location, seen) = fake_router("203.0.113.9", true, 5);
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
        let deadline = Instant::now() + Duration::from_secs(5);
        let m = map_via_location(&location, local, 3600, deadline).unwrap();
        assert_eq!(m.method, "UPnP");
        assert_eq!(m.lease_secs, 3600);
        assert_eq!(*m.external.ip(), Ipv4Addr::new(203, 0, 113, 9));
        assert_ne!(
            m.external.port(),
            50123,
            "the conflicting port was not kept"
        );
        let port = m.external.port();
        m.remove();
        let seen = seen.recv_timeout(Duration::from_secs(10)).unwrap();
        let names: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "GET /rootDesc.xml HTTP/1.1",
                "GetExternalIPAddress",
                "AddPortMapping",
                "AddPortMapping",
                "DeletePortMapping"
            ]
        );
        let first = &seen[2].1;
        assert_eq!(arg(first, "NewExternalPort"), "50123");
        let add = &seen[3].1;
        assert_eq!(arg(add, "NewExternalPort"), port.to_string());
        assert_eq!(arg(add, "NewProtocol"), "UDP");
        assert_eq!(arg(add, "NewInternalPort"), "50123");
        assert_eq!(arg(add, "NewInternalClient"), "127.0.0.1");
        assert_eq!(arg(add, "NewEnabled"), "1");
        assert_eq!(arg(add, "NewPortMappingDescription"), DESCRIPTION);
        assert_eq!(arg(add, "NewLeaseDuration"), "3600");
        let del = &seen[4].1;
        assert_eq!(arg(del, "NewExternalPort"), port.to_string());
        assert_eq!(arg(del, "NewProtocol"), "UDP");
    }

    /// A router whose own internet address is private (double NAT) gets
    /// no mapping: it would not help.
    #[test]
    fn upnp_refuses_a_router_behind_another_nat() {
        let (location, seen) = fake_router("100.64.12.34", false, 2);
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
        let deadline = Instant::now() + Duration::from_secs(5);
        let e = map_via_location(&location, local, 3600, deadline).unwrap_err();
        assert!(e.contains("private"), "{e}");
        let seen = seen.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].0, "GetExternalIPAddress");
    }

    #[test]
    fn http_gives_up_at_the_deadline() {
        // Accepts but never answers.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let start = Instant::now();
        let e = http(&url, "GET", &[], b"", start + Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("stopped answering"), "{e}");
        assert!(start.elapsed() < Duration::from_secs(2));
        drop(listener);
    }

    /// The OS routing table is read (no packets are sent): the full-path
    /// route.exe runs and its output parses.
    #[test]
    #[cfg(windows)]
    fn route_table_reads() {
        let gws = os_default_gateways(Ipv4Addr::new(192, 168, 1, 20));
        assert!(gws.iter().all(|g| !g.is_unspecified()), "{gws:?}");
    }

    /// URLs from the LAN name an address; a name is refused before any
    /// lookup (a DNS lookup would ignore the deadline).
    #[test]
    fn http_refuses_host_names() {
        let start = Instant::now();
        let e = http("http://localhost:1/x", "GET", &[], b"", start + Duration::from_secs(5)).unwrap_err();
        assert!(e.contains("not an IPv4 address"), "{e}");
        assert!(start.elapsed() < Duration::from_millis(100));
    }

    /// An SSDP answer may only point at the device that sent it.
    #[test]
    fn ssdp_location_must_be_the_sender() {
        let lan = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1));
        assert!(location_is_on("http://192.168.1.1:5000/rootDesc.xml", lan));
        assert!(!location_is_on("http://192.168.1.2:5000/rootDesc.xml", lan));
        assert!(!location_is_on("http://router.lan/rootDesc.xml", lan));
        assert!(!location_is_on("http://203.0.113.5/x", lan));
    }

    /// Serves one canned answer per connection, made by `answer` from the
    /// request's first line, on 127.0.0.1, for `connections` connections
    /// or 30 seconds. An answer of `None` holds the connection open
    /// without a word, for `hold`.
    fn canned_router(
        connections: usize,
        hold: Duration,
        mut answer: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
    ) -> Canned {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let location = format!("http://{}/rootDesc.xml", listener.local_addr().unwrap());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let t = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(30);
            let mut served = 0;
            while served < connections
                && Instant::now() < end
                && !stopped.load(std::sync::atomic::Ordering::Relaxed)
            {
                let Ok((mut s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                served += 1;
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut data = Vec::new();
                let mut b = [0u8; 2048];
                // The request: its head and the body its Content-Length gives.
                loop {
                    let Ok(n) = s.read(&mut b) else { break };
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&b[..n]);
                    if let Some(e) = find(&data, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..e]).into_owned();
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("Content-Length: "))
                            .map_or(0, |v| v.trim().parse().unwrap_or(0));
                        if data.len() >= e + 4 + len {
                            break;
                        }
                    }
                }
                let first = String::from_utf8_lossy(&data).lines().next().unwrap_or("").to_string();
                match answer(&first) {
                    Some(reply) => {
                        let _ = s.write_all(&reply);
                    }
                    None => std::thread::sleep(hold),
                }
            }
        });
        Canned { location, stop, thread: Some(t) }
    }

    /// A [`canned_router`]; stops serving when dropped.
    struct Canned {
        location: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Canned {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// A router (or a device answering for it) that says anything at all:
    /// random and mutated descriptions, SOAP answers and HTTP framing,
    /// chunked or not, truncated, oversized, slow. Mapping must fail or
    /// succeed within its deadline, never panic, and only ever call the
    /// device that answered.
    #[test]
    fn fuzz_upnp_against_a_hostile_router() {
        struct Rng(u64);
        impl Rng {
            fn next(&mut self) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0
            }
            fn below(&mut self, n: u64) -> u64 {
                self.next() % n.max(1)
            }
        }
        fn mutate(rng: &mut Rng, mut b: Vec<u8>) -> Vec<u8> {
            if rng.below(2) == 0 {
                return b;
            }
            for _ in 0..1 + rng.below(4) {
                match rng.below(7) {
                    0 if !b.is_empty() => {
                        let at = rng.below(b.len() as u64) as usize;
                        b[at] = rng.next() as u8;
                    }
                    1 => b.truncate(rng.below(b.len() as u64 + 1) as usize),
                    2 if !b.is_empty() => {
                        // Repeat a slice: nested and unclosed tags.
                        let at = rng.below(b.len() as u64) as usize;
                        let len = (rng.below(40) as usize).min(b.len() - at);
                        let piece = b[at..at + len].to_vec();
                        for _ in 0..rng.below(50) {
                            b.splice(at..at, piece.iter().copied());
                        }
                    }
                    3 => {
                        let at = rng.below(b.len() as u64 + 1) as usize;
                        let junk = ["<", "</", ">", "</service>", "<service>", "&amp;", "é", "\u{0}", "\r\n", "<URLBase>http://10.9.9.9/</URLBase>", "<controlURL>http://10.9.9.9/c</controlURL>", "<controlURL>http://name.invalid/c</controlURL>"];
                        let j = junk[rng.below(junk.len() as u64) as usize];
                        b.splice(at..at, j.bytes());
                    }
                    _ => {}
                }
            }
            b
        }
        fn frame(rng: &mut Rng, status: &str, body: &[u8]) -> Vec<u8> {
            let mut r = format!("HTTP/1.1 {status}\r\nContent-Type: text/xml\r\n").into_bytes();
            match rng.below(5) {
                0 => {
                    r.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n");
                    let mut at = 0;
                    while at < body.len() {
                        let n = (1 + rng.below(700) as usize).min(body.len() - at);
                        let size = match rng.below(12) {
                            0 => "FFFFFFFF".to_string(),
                            1 => "zz".to_string(),
                            2 => format!("{:x}", n + 5),
                            _ => format!("{n:x}"),
                        };
                        r.extend_from_slice(format!("{size}\r\n").as_bytes());
                        r.extend_from_slice(&body[at..at + n]);
                        r.extend_from_slice(b"\r\n");
                        at += n;
                    }
                    if rng.below(4) != 0 {
                        r.extend_from_slice(b"0\r\n\r\n");
                    }
                }
                1 => r.extend_from_slice(format!("Content-Length: {}\r\n\r\n", rng.next()).as_bytes()),
                2 => {
                    r.extend_from_slice(b"\r\n");
                    r.extend_from_slice(body);
                }
                _ => {
                    let len = if rng.below(6) == 0 { body.len() + rng.below(100) as usize } else { body.len() };
                    r.extend_from_slice(format!("Content-Length: {len}\r\n\r\n").as_bytes());
                    r.extend_from_slice(body);
                }
            }
            r
        }

        let ip_answer = |ip: &str| {
            format!("<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><u:GetExternalIPAddressResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"><NewExternalIPAddress>{ip}</NewExternalIPAddress></u:GetExternalIPAddressResponse></s:Body></s:Envelope>")
        };
        let fault = |code: &str| {
            format!("<s:Envelope><s:Body><s:Fault><detail><UPnPError><errorCode>{code}</errorCode><errorDescription>é&amp;</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>")
        };

        let rounds = 120;
        let mut rng = Rng(0xF00D_FACE_CAFE_BEEF);
        let mut outcomes = [0u32; 2];
        let start = Instant::now();
        for _ in 0..rounds {
            let mut r = Rng(rng.next());
            let server = canned_router(8, Duration::from_millis(400), move |first| {
                if r.below(25) == 0 {
                    return None; // silent
                }
                let (status, body) = if first.starts_with("GET") {
                    ("200 OK", mutate(&mut r, ROUTER_DESC.as_bytes().to_vec()))
                } else if r.below(3) == 0 {
                    let code = ["718", "725", "x", "4294967296"][r.below(4) as usize];
                    ("500 Internal Server Error", mutate(&mut r, fault(code).into_bytes()))
                } else {
                    let ip = ["203.0.113.9", "10.0.0.1", "999.1.1.1", "", "203.0.113.9 "][r.below(5) as usize];
                    ("200 OK", mutate(&mut r, ip_answer(ip).into_bytes()))
                };
                let status = if r.below(20) == 0 { "banana" } else { status };
                if r.below(30) == 0 {
                    return Some((0..r.below(5000)).map(|_| r.next() as u8).collect());
                }
                Some(frame(&mut r, status, &body))
            });
            let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
            let t = Instant::now();
            let deadline = t + Duration::from_millis(250);
            let result = map_via_location(&server.location, local, 3600, deadline);
            assert!(t.elapsed() < Duration::from_millis(1250), "took {:?}", t.elapsed());
            if let Ok(m) = &result {
                assert!(is_public(*m.external.ip()), "{m:?}");
            }
            outcomes[result.is_ok() as usize] += 1;
            drop(server);
        }
        println!("{rounds} hostile routers: {} mapped, {} failed, {:.1} s", outcomes[1], outcomes[0], start.elapsed().as_secs_f32());
        assert!(outcomes[1] > 0, "the fuzz never got as far as a mapping");
    }

    /// Random and mutated input to every parser the LAN can reach: SSDP,
    /// HTTP framing and chunks, XML, SOAP faults, URLs, NAT-PMP and PCP
    /// replies, and the route tables (which the LAN cannot write, but are
    /// fuzzed alike). No panic, and bounded output.
    #[test]
    fn fuzz_router_parsers() {
        let mut x = 0x0DDB_A11C_AFE5_EED5u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let seeds: [&[u8]; 8] = [
            b"HTTP/1.1 200 OK\r\nST: urn:schemas-upnp-org:service:WANIPConnection:1\r\nLOCATION: http://192.168.1.1:5000/rootDesc.xml\r\nSERVER: x\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n3;x=y\r\nabc\r\n0\r\n\r\n",
            b"HTTP/1.0 500 Oops\r\nContent-Length: 12\r\n\r\nhello world!",
            ROUTER_DESC.as_bytes(),
            DSL_DESC.as_bytes(),
            b"<s:Fault><detail><UPnPError><errorCode>718</errorCode><errorDescription>A&amp;B</errorDescription></UPnPError></detail></s:Fault>",
            b" 0.0.0.0          0.0.0.0      192.168.1.1     192.168.1.20     25\n0.0.0.0 0.0.0.0 10.0.0.1 10.0.0.2 1\n",
            b"Iface\tDestination\tGateway\tFlags\neth0\t00000000\t0101A8C0\t0003\n",
        ];
        let nonce = [7u8; 12];
        let mut found = 0usize;
        for i in 0..12_000 {
            let mut b = seeds[i % seeds.len()].to_vec();
            for _ in 0..next() % 6 {
                match next() % 5 {
                    0 if !b.is_empty() => {
                        let at = (next() % b.len() as u64) as usize;
                        b[at] = next() as u8;
                    }
                    1 => b.truncate((next() % (b.len() as u64 + 1)) as usize),
                    2 => {
                        let at = (next() % (b.len() as u64 + 1)) as usize;
                        let bits: [&[u8]; 8] = [b"<", b"</", b">", b"\r\n", "é".as_bytes(), b"FFFFFFFF\r\n", b":", b"/"];
                        let j = bits[(next() % 8) as usize];
                        b.splice(at..at, j.iter().copied());
                    }
                    3 => b = (0..next() % 200).map(|_| next() as u8).collect(),
                    _ => {}
                }
            }
            let text = String::from_utf8_lossy(&b);
            found += parse_ssdp(&text).is_some() as usize;
            let _ = location_is_on(&text, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)));
            for eof in [false, true] {
                if let Ok(Some((_, body))) = parse_http_response(&b, eof) {
                    assert!(body.len() <= b.len());
                }
            }
            if let Ok(Some(body)) = decode_chunked(&b) {
                assert!(body.len() <= MAX_HTTP);
            }
            let services = wan_services(&text, "http://192.168.1.1:5000/a/b.xml");
            found += services.len();
            for (_, ctl) in &services {
                let _ = parse_http_url(ctl);
            }
            let _ = parse_soap_fault(500, &text);
            let _ = elements(&text, "service");
            let _ = unescape(&text);
            let _ = parse_http_url(&text);
            let _ = join_url(&text, &text);
            let _ = join_url("http://10.0.0.1:5000/dev/desc.xml", &text);
            let _ = parse_natpmp_external(&b);
            let _ = parse_natpmp_map(&b, 50123);
            let _ = parse_pcp_map(&b, &nonce);
            let _ = parse_route_print(&text, Ipv4Addr::new(192, 168, 1, 20));
            let _ = parse_proc_net_route(&text);
        }
        assert!(found > 100, "{found}");
    }

    /// A NAT-PMP or PCP gateway that answers every request with random
    /// or mutated replies: the mapping succeeds or fails within its
    /// deadline, never panics, and never reports a private address.
    #[test]
    fn fuzz_natpmp_against_a_lying_gateway() {
        let mut x = 0xBADC_0FFE_E0DD_F00Du64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut results = [0u32; 2];
        for _ in 0..24 {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
            let SocketAddr::V4(gw) = s.local_addr().unwrap() else { unreachable!() };
            let seed = next();
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stopped = stop.clone();
            let t = std::thread::spawn(move || {
                let mut x = seed | 1;
                let mut next = move || {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x
                };
                let mut buf = [0u8; 1100];
                while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
                    let req = buf[..n].to_vec();
                    let mut r: Vec<u8> = match (req.first(), req.get(1)) {
                        (Some(0), Some(0)) if next() % 3 == 0 => vec![2, 0x80, 0, 1, 0, 0, 0, 0],
                        (Some(0), Some(0)) => vec![0, 128, 0, (next() % 2) as u8, 0, 0, 0, 1, 203, 0, 113, next() as u8],
                        (Some(0), Some(1)) => {
                            let mut r = vec![0, 129, 0, (next() % 3 == 0) as u8, 0, 0, 0, 1];
                            r.extend_from_slice(&req[4..6]);
                            r.extend_from_slice(&(next() as u16).to_be_bytes());
                            r.extend_from_slice(&(next() as u32).to_be_bytes());
                            r
                        }
                        (Some(2), _) => {
                            let mut r = req.clone();
                            r.resize(60, 0);
                            r[1] = 0x81;
                            r[3] = (next() % 4 == 0) as u8;
                            r[56..60].copy_from_slice(&(next() as u32).to_be_bytes());
                            r
                        }
                        _ => (0..next() % 80).map(|_| next() as u8).collect(),
                    };
                    for _ in 0..next() % 3 {
                        if r.is_empty() {
                            break;
                        }
                        let at = (next() % r.len() as u64) as usize;
                        match next() % 3 {
                            0 => r[at] = next() as u8,
                            1 => r.truncate(at),
                            _ => r.extend((0..next() % 40).map(|_| next() as u8)),
                        }
                    }
                    let _ = s.send_to(&r, from);
                }
            });
            let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
            let start = Instant::now();
            let r = natpmp_map(local, &[gw], 3600, start + Duration::from_millis(200));
            assert!(start.elapsed() < Duration::from_millis(1200), "{:?}", start.elapsed());
            if let Ok(m) = &r {
                assert!(is_public(*m.external.ip()), "{m:?}");
                match &m.how {
                    How::NatPmp { gateway, .. } | How::Pcp { gateway, .. } => assert_eq!(*gateway, gw),
                    How::Upnp { .. } => panic!("not a NAT-PMP mapping"),
                }
            }
            results[r.is_ok() as usize] += 1;
            if let Ok(m) = r {
                m.remove();
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            t.join().unwrap();
        }
        assert!(results[1] > 0 && results[0] > 0, "{results:?}");
    }

    /// A description whose control URL names another device: that device
    /// is not called.
    #[test]
    fn control_url_on_another_device_is_not_called() {
        let desc = ROUTER_DESC.replace("<controlURL>/ctl/IPConn", "<controlURL>http://10.9.9.9/ctl/IPConn");
        let server = canned_router(1, Duration::ZERO, move |_| {
            Some(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{desc}", desc.len()).into_bytes())
        });
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
        let start = Instant::now();
        let e = map_via_location(&server.location, local, 3600, start + Duration::from_secs(5)).unwrap_err();
        assert!(e.contains("no WAN connection service"), "{e}");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    // ------------------------------------------------ fake NAT-PMP router

    /// A NAT-PMP gateway on loopback. With `pcp`, it answers version 0
    /// with "version 2 only" and then speaks PCP. It ignores the first
    /// request of all, so the client has to resend. Returns its address
    /// and, at the end, the requests it got.
    fn fake_pmp(pcp: bool, requests: usize) -> (SocketAddrV4, mpsc::Receiver<Vec<Vec<u8>>>) {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let SocketAddr::V4(addr) = s.local_addr().unwrap() else {
            unreachable!()
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut got = Vec::new();
            let mut buf = [0u8; 1100];
            while got.len() < requests {
                let Ok((n, from)) = s.recv_from(&mut buf) else {
                    break;
                };
                let req = buf[..n].to_vec();
                got.push(req.clone());
                if got.len() == 1 {
                    continue; // "lost"
                }
                let reply: Vec<u8> = match (req[0], req[1]) {
                    (0, _) if pcp => vec![
                        2, 0x80, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                    ],
                    (0, 0) => vec![0, 128, 0, 0, 0, 0, 0, 1, 203, 0, 113, 7],
                    (0, 1) => {
                        let mut r = vec![0, 129, 0, 0, 0, 0, 0, 1];
                        r.extend_from_slice(&req[4..6]);
                        let ext = if req[8..12] == [0; 4] {
                            [0, 0]
                        } else {
                            41000u16.to_be_bytes()
                        };
                        r.extend_from_slice(&ext);
                        r.extend_from_slice(&req[8..12]);
                        r
                    }
                    (2, 1) => {
                        let mut r = req.clone();
                        r[1] = 0x81;
                        r[2] = 0;
                        r[3] = 0;
                        r[8..24].fill(0);
                        r[42..44].copy_from_slice(&42000u16.to_be_bytes());
                        r[44..60].copy_from_slice(&v4_mapped(Ipv4Addr::new(198, 51, 100, 4)));
                        r
                    }
                    _ => continue,
                };
                s.send_to(&reply, from).unwrap();
            }
            let _ = tx.send(got);
        });
        (addr, rx)
    }

    #[test]
    fn natpmp_end_to_end_against_a_fake_router() {
        let (gw, rx) = fake_pmp(false, 4);
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
        // A dead guess beside the real one costs nothing.
        let dead = SocketAddrV4::new(Ipv4Addr::LOCALHOST, {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.local_addr().unwrap().port()
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let m = natpmp_map(local, &[dead, gw], 3600, deadline).unwrap();
        assert_eq!(m.method, "NAT-PMP");
        assert_eq!(m.external, "203.0.113.7:41000".parse().unwrap());
        assert_eq!(m.lease_secs, 3600);
        m.remove();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got[0], [0, 0]);
        assert_eq!(got[1], [0, 0], "resent after a loss");
        assert_eq!(got[2], natpmp_map_request(50123, 50123, 3600));
        assert_eq!(got[3], natpmp_map_request(50123, 0, 0), "removal");
    }

    #[test]
    fn pcp_end_to_end_against_a_fake_router() {
        let (gw, rx) = fake_pmp(true, 4);
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123);
        let deadline = Instant::now() + Duration::from_secs(3);
        let m = natpmp_map(local, &[gw], 600, deadline).unwrap();
        assert_eq!(m.method, "PCP");
        assert_eq!(m.external, "198.51.100.4:42000".parse().unwrap());
        assert_eq!(m.lease_secs, 600);
        m.remove();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got[2].len(), 60);
        assert_eq!(&got[2][..2], &[2, 1]);
        assert_eq!(&got[2][4..8], &600u32.to_be_bytes());
        assert_eq!(&got[3][4..8], &[0; 4], "removal has lifetime 0");
        assert_eq!(&got[3][24..36], &got[2][24..36], "removal reuses the nonce");
    }

    #[test]
    fn natpmp_gives_up_quickly_with_no_router() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(silent) = s.local_addr().unwrap() else {
            unreachable!()
        };
        let start = Instant::now();
        let e = natpmp_map(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123),
            &[silent],
            3600,
            start + Duration::from_secs(3),
        )
        .unwrap_err();
        assert_eq!(e, "no answer from the router");
        assert!(
            start.elapsed() < Duration::from_millis(1000),
            "{:?}",
            start.elapsed()
        );
        drop(s);
    }

    /// Read-only look at the real network: SSDP search, the device
    /// description, and GetExternalIPAddress. Nothing is mapped. Prints
    /// the router's make and whether its address is public, not the
    /// addresses themselves.
    #[test]
    #[ignore = "searches the real LAN for a router (read-only)"]
    fn real_router_discovery_read_only() {
        let lan = crate::link::lan_ipv4().expect("no network");
        println!("default gateway candidates: {}", gateways(lan).len());
        let deadline = Instant::now() + Duration::from_secs(3);
        let routers = match ssdp_discover(lan, deadline) {
            Ok(r) => r,
            Err(e) => {
                println!("UPnP: {e}");
                return;
            }
        };
        for r in routers {
            println!("SSDP answer: ST {} / SERVER {}", r.st, r.server);
            let deadline = Instant::now() + Duration::from_secs(3);
            let (status, body) = match http(&r.location, "GET", &[], b"", deadline) {
                Ok(x) => x,
                Err(e) => {
                    println!("  description: {e}");
                    continue;
                }
            };
            let desc = String::from_utf8_lossy(&body);
            println!(
                "  description HTTP {status}, {} bytes; manufacturer {:?}, model {:?} {:?}",
                body.len(),
                element(&desc, "manufacturer"),
                element(&desc, "modelName"),
                element(&desc, "modelNumber"),
            );
            for (service, ctl) in wan_services(&desc, &r.location) {
                match external_ip(&ctl, &service, deadline) {
                    Ok(ip) => println!("  {service}: external address public = {}", is_public(ip)),
                    Err(e) => println!("  {service}: {e}"),
                }
            }
        }
    }
}
