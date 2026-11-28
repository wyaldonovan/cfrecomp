//! A minimal STUN client (RFC 5389): asks a public server which address and
//! port our UDP socket appears as on the internet.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// Public STUN servers tried in order.
pub const STUN_SERVERS: &[&str] = &["stun.l.google.com:19302", "stun.cloudflare.com:3478"];

const MAGIC: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
/// The pre-RFC code some servers still send for XOR-MAPPED-ADDRESS.
const ATTR_XOR_MAPPED_ADDRESS_OLD: u16 = 0x8020;
/// How often a request is sent again while waiting.
const RETRANSMIT: Duration = Duration::from_millis(250);

/// A 20-byte Binding request with the given transaction id.
pub fn binding_request(txid: &[u8; 12]) -> [u8; 20] {
    let mut b = [0u8; 20];
    b[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    // Length 0: no attributes.
    b[4..8].copy_from_slice(&MAGIC.to_be_bytes());
    b[8..20].copy_from_slice(txid);
    b
}

/// Reads the mapped address from a Binding success response. Prefers
/// XOR-MAPPED-ADDRESS and falls back to MAPPED-ADDRESS. Returns `None` if
/// the packet is not a success response for `txid`.
pub fn parse_binding_response(buf: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if buf.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([buf[0], buf[1]]);
    let len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    if msg_type != BINDING_SUCCESS
        || buf[4..8] != MAGIC.to_be_bytes()
        || &buf[8..20] != txid
        || buf.len() < 20 + len
    {
        return None;
    }

    let mut xor_mapped = None;
    let mut mapped = None;
    let mut at = 20;
    let end = 20 + len;
    while at + 4 <= end {
        let kind = u16::from_be_bytes([buf[at], buf[at + 1]]);
        let alen = u16::from_be_bytes([buf[at + 2], buf[at + 3]]) as usize;
        let value_at = at + 4;
        if value_at + alen > end {
            return None;
        }
        let value = &buf[value_at..value_at + alen];
        match kind {
            ATTR_XOR_MAPPED_ADDRESS | ATTR_XOR_MAPPED_ADDRESS_OLD => {
                xor_mapped = xor_mapped.or_else(|| parse_address(value, Some(txid)));
            }
            ATTR_MAPPED_ADDRESS => mapped = mapped.or_else(|| parse_address(value, None)),
            _ => {}
        }
        // Attributes are padded to a multiple of four bytes.
        at = value_at + alen.div_ceil(4) * 4;
    }
    xor_mapped.or(mapped)
}

/// Parses an address attribute value; `xor` holds the transaction id when
/// the value is XOR-encoded.
fn parse_address(v: &[u8], xor: Option<&[u8; 12]>) -> Option<SocketAddr> {
    if v.len() < 4 {
        return None;
    }
    let family = v[1];
    let mut port = u16::from_be_bytes([v[2], v[3]]);
    let mut key = [0u8; 16];
    key[0..4].copy_from_slice(&MAGIC.to_be_bytes());
    if let Some(txid) = xor {
        key[4..16].copy_from_slice(txid);
        port ^= (MAGIC >> 16) as u16;
    } else {
        key = [0; 16];
    }
    match family {
        0x01 if v.len() >= 8 => {
            let mut o = [0u8; 4];
            for i in 0..4 {
                o[i] = v[4 + i] ^ key[i];
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(o)), port))
        }
        0x02 if v.len() >= 20 => {
            let mut o = [0u8; 16];
            for i in 0..16 {
                o[i] = v[4 + i] ^ key[i];
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(o)), port))
        }
        _ => None,
    }
}

/// Asks each server in turn for our public IPv4 address, waiting up to
/// `timeout` per server and resending the request meanwhile. Only the
/// socket's read timeout is changed, and it is put back before returning;
/// a non-blocking socket stays non-blocking.
pub fn public_addr(
    sock: &UdpSocket,
    servers: &[&str],
    timeout: Duration,
) -> Result<SocketAddrV4, String> {
    let previous = sock.read_timeout().map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_millis(20)))
        .map_err(|e| e.to_string())?;
    let result = ask_servers(sock, servers, timeout);
    let _ = sock.set_read_timeout(previous);
    result
}

/// Sends one Binding request through `sock` to the first of
/// [`STUN_SERVERS`] that resolves, and does not wait for the answer. This
/// keeps the router's mapping for the socket alive while a player waits
/// (routers forget idle UDP mappings after 30 s or so; every 15 s is
/// plenty). The answer, when it comes, is ignored by the handshake and by
/// the link. It never waits: the server's address is looked up once on a
/// background thread (DNS can take seconds) and remembered; calls before
/// it is known send nothing.
pub fn keepalive(sock: &UdpSocket) {
    static CACHE: std::sync::OnceLock<Lookup> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Lookup::new(STUN_SERVERS.iter().map(|s| s.to_string()).collect()));
    keepalive_with(sock, cache);
}

/// A STUN server address being looked up in the background.
struct Lookup {
    servers: Vec<String>,
    addr: std::sync::Arc<std::sync::Mutex<Option<SocketAddr>>>,
    started: std::sync::atomic::AtomicBool,
}

impl Lookup {
    fn new(servers: Vec<String>) -> Lookup {
        Lookup { servers, addr: Default::default(), started: Default::default() }
    }

    /// The address if known; otherwise starts the lookup (once).
    fn get(&self) -> Option<SocketAddr> {
        let known = *self.addr.lock().unwrap_or_else(|e| e.into_inner());
        if known.is_none() && !self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let (servers, slot) = (self.servers.clone(), self.addr.clone());
            std::thread::spawn(move || {
                let names: Vec<&str> = servers.iter().map(String::as_str).collect();
                let found = resolve_first(&names);
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = found;
            });
        }
        known
    }
}

/// [`keepalive`] with a given lookup. True if a request was sent.
fn keepalive_with(sock: &UdpSocket, lookup: &Lookup) -> bool {
    match lookup.get() {
        Some(addr) => send_request(sock, addr),
        None => false,
    }
}

/// The first IPv4 address any of `servers` resolves to.
fn resolve_first(servers: &[&str]) -> Option<SocketAddr> {
    servers.iter().find_map(|s| {
        s.to_socket_addrs()
            .ok()
            .and_then(|mut it| it.find(SocketAddr::is_ipv4))
    })
}

fn send_request(sock: &UdpSocket, addr: SocketAddr) -> bool {
    let mut txid = [0u8; 12];
    if getrandom::getrandom(&mut txid).is_err() {
        return false;
    }
    sock.send_to(&binding_request(&txid), addr).is_ok()
}

fn ask_servers(
    sock: &UdpSocket,
    servers: &[&str],
    timeout: Duration,
) -> Result<SocketAddrV4, String> {
    let mut last_error = String::from("No STUN servers were given");
    for server in servers {
        let addr = match server
            .to_socket_addrs()
            .map(|mut it| it.find(SocketAddr::is_ipv4))
        {
            Ok(Some(a)) => a,
            Ok(None) => {
                last_error = format!("{server} has no IPv4 address");
                continue;
            }
            Err(e) => {
                last_error = format!("Could not look up {server}: {e}");
                continue;
            }
        };
        match ask_one(sock, addr, timeout) {
            Ok(a) => return Ok(a),
            Err(e) => last_error = format!("{server}: {e}"),
        }
    }
    Err(last_error)
}

fn ask_one(
    sock: &UdpSocket,
    server: SocketAddr,
    timeout: Duration,
) -> Result<SocketAddrV4, String> {
    let mut txid = [0u8; 12];
    getrandom::getrandom(&mut txid).map_err(|e| e.to_string())?;
    let request = binding_request(&txid);
    let deadline = Instant::now() + timeout;
    let mut next_send = Instant::now();
    let mut buf = [0u8; 1024];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err("no answer".into());
        }
        if now >= next_send {
            // A failed send (no route yet) is retried like a lost packet.
            let _ = sock.send_to(&request, server);
            next_send = now + RETRANSMIT;
        }
        match sock.recv_from(&mut buf) {
            Ok((n, _from)) => match parse_binding_response(&buf[..n], &txid) {
                Some(SocketAddr::V4(a)) => return Ok(a),
                Some(SocketAddr::V6(_)) => return Err("answered with an IPv6 address".into()),
                None => {}
            },
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                // A non-blocking socket ignores the read timeout.
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::ConnectionReset) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TXID: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

    fn header(len: u16, txid: &[u8; 12]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&BINDING_SUCCESS.to_be_bytes());
        b.extend_from_slice(&len.to_be_bytes());
        b.extend_from_slice(&MAGIC.to_be_bytes());
        b.extend_from_slice(txid);
        b
    }

    fn attr(kind: u16, value: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&kind.to_be_bytes());
        b.extend_from_slice(&(value.len() as u16).to_be_bytes());
        b.extend_from_slice(value);
        while b.len() % 4 != 0 {
            b.push(0);
        }
        b
    }

    fn mapped_v4(ip: [u8; 4], port: u16) -> Vec<u8> {
        let mut v = vec![0, 1];
        v.extend_from_slice(&port.to_be_bytes());
        v.extend_from_slice(&ip);
        attr(ATTR_MAPPED_ADDRESS, &v)
    }

    fn xor_mapped_v4(ip: [u8; 4], port: u16) -> Vec<u8> {
        let m = MAGIC.to_be_bytes();
        let mut v = vec![0, 1];
        v.extend_from_slice(&(port ^ (MAGIC >> 16) as u16).to_be_bytes());
        for i in 0..4 {
            v.push(ip[i] ^ m[i]);
        }
        attr(ATTR_XOR_MAPPED_ADDRESS, &v)
    }

    fn response(attrs: &[Vec<u8>], txid: &[u8; 12]) -> Vec<u8> {
        let body: Vec<u8> = attrs.concat();
        let mut b = header(body.len() as u16, txid);
        b.extend_from_slice(&body);
        b
    }

    /// Random and mutated responses, as from a hostile server or a
    /// stranger guessing at the socket: parsing never panics or loops.
    #[test]
    fn fuzz_binding_responses() {
        let mut x = 0xA5A5_5A5A_1234_8765u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let good = response(
            &[mapped_v4([10, 0, 0, 1], 9), xor_mapped_v4([203, 0, 113, 7], 50123), attr(0x8022, b"srv")],
            &TXID,
        );
        let mut found = 0;
        for _ in 0..200_000 {
            let mut r = good.clone();
            for _ in 0..next() % 6 {
                match next() % 5 {
                    0 => {
                        let at = (next() % r.len() as u64) as usize;
                        r[at] = next() as u8;
                    }
                    // A length field, the header's or an attribute's.
                    1 => {
                        let at = [2usize, 22, 34, 46][(next() % 4) as usize].min(r.len() - 1);
                        r[at] = next() as u8;
                    }
                    2 => r.truncate((next() % (r.len() as u64 + 1)) as usize),
                    3 => r.extend((0..next() % 64).map(|_| next() as u8)),
                    _ => r = (0..next() % 120).map(|_| next() as u8).collect(),
                }
                if r.is_empty() {
                    r.push(0);
                }
            }
            if next() % 3 == 0 && r.len() >= 20 {
                r[0..2].copy_from_slice(&BINDING_SUCCESS.to_be_bytes());
                r[4..8].copy_from_slice(&MAGIC.to_be_bytes());
                r[8..20].copy_from_slice(&TXID);
            }
            found += parse_binding_response(&r, &TXID).is_some() as u32;
        }
        assert!(found > 1000, "{found}");
    }

    #[test]
    fn reads_xor_mapped_address() {
        let r = response(&[xor_mapped_v4([203, 0, 113, 7], 50123)], &TXID);
        assert_eq!(
            parse_binding_response(&r, &TXID),
            Some("203.0.113.7:50123".parse().unwrap())
        );
    }

    #[test]
    fn reads_mapped_address() {
        let r = response(
            &[
                attr(0x8022, b"some server"),
                mapped_v4([198, 51, 100, 9], 3478),
            ],
            &TXID,
        );
        assert_eq!(
            parse_binding_response(&r, &TXID),
            Some("198.51.100.9:3478".parse().unwrap())
        );
    }

    #[test]
    fn prefers_xor_mapped_address() {
        let r = response(
            &[
                mapped_v4([10, 0, 0, 1], 1),
                xor_mapped_v4([203, 0, 113, 7], 2),
            ],
            &TXID,
        );
        assert_eq!(
            parse_binding_response(&r, &TXID),
            Some("203.0.113.7:2".parse().unwrap())
        );
    }

    #[test]
    fn reads_xor_mapped_ipv6() {
        let ip: Ipv6Addr = "2001:db8::1234".parse().unwrap();
        let mut key = MAGIC.to_be_bytes().to_vec();
        key.extend_from_slice(&TXID);
        let mut v = vec![0, 2];
        v.extend_from_slice(&(9000u16 ^ (MAGIC >> 16) as u16).to_be_bytes());
        for (i, b) in ip.octets().iter().enumerate() {
            v.push(b ^ key[i]);
        }
        let r = response(&[attr(ATTR_XOR_MAPPED_ADDRESS, &v)], &TXID);
        assert_eq!(
            parse_binding_response(&r, &TXID),
            Some(SocketAddr::new(ip.into(), 9000))
        );
    }

    #[test]
    fn rejects_wrong_txid_and_junk() {
        let r = response(&[xor_mapped_v4([203, 0, 113, 7], 50123)], &TXID);
        let mut other = TXID;
        other[0] ^= 1;
        assert_eq!(parse_binding_response(&r, &other), None);
        assert_eq!(parse_binding_response(&r[..19], &TXID), None);
        let mut bad_type = r.clone();
        bad_type[1] = 0x11; // an error response
        assert_eq!(parse_binding_response(&bad_type, &TXID), None);
        let truncated = &r[..r.len() - 2];
        assert_eq!(parse_binding_response(truncated, &TXID), None);
        assert_eq!(parse_binding_response(&response(&[], &TXID), &TXID), None);
    }

    /// A fake server on loopback answers the second request it gets, so the
    /// client has to resend.
    #[test]
    fn public_addr_against_fake_server_with_retransmit() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let server_addr = server.local_addr().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            server
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = [0u8; 512];
            let mut seen = 0;
            loop {
                let (n, from) = server.recv_from(&mut buf).unwrap();
                assert_eq!(n, 20);
                seen += 1;
                if seen < 2 {
                    continue;
                }
                let txid: [u8; 12] = buf[8..20].try_into().unwrap();
                let r = response(&[xor_mapped_v4([203, 0, 113, 7], 4242)], &txid);
                server.send_to(&r, from).unwrap();
                return seen;
            }
        });
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.set_nonblocking(true).unwrap();
        let got = public_addr(&client, &[&server_addr], Duration::from_secs(3)).unwrap();
        assert_eq!(got, "203.0.113.7:4242".parse().unwrap());
        assert_eq!(handle.join().unwrap(), 2);
        // Still non-blocking: an empty read returns at once.
        let mut buf = [0u8; 8];
        assert_eq!(
            client.recv_from(&mut buf).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }

    #[test]
    fn public_addr_restores_read_timeout() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let server_addr = server.local_addr().unwrap().to_string();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(777)))
            .unwrap();
        let err = public_addr(&client, &[&server_addr], Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("no answer"), "{err}");
        assert_eq!(
            client.read_timeout().unwrap(),
            Some(Duration::from_millis(777))
        );
    }

    /// One binding request goes to the first server that resolves, and the
    /// call does not wait for an answer.
    #[test]
    fn keepalive_sends_one_request_without_waiting() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let server_addr = server.local_addr().unwrap().to_string();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.set_nonblocking(true).unwrap();
        // The first name does not resolve (slowly, on some networks): no
        // call may wait for that; a later one sends once the second is known.
        let lookup = Lookup::new(vec!["no-such-host.invalid:3478".into(), server_addr.clone()]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let started = Instant::now();
            let sent = keepalive_with(&client, &lookup);
            assert!(started.elapsed() < Duration::from_millis(50), "a keepalive waited {:?}", started.elapsed());
            if sent {
                break;
            }
            assert!(Instant::now() < deadline, "never sent");
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(n, 20);
        assert_eq!(&buf[0..2], &BINDING_REQUEST.to_be_bytes());
        assert_eq!(&buf[4..8], &MAGIC.to_be_bytes());
        assert_eq!(from, client.local_addr().unwrap());
        let bad = Lookup::new(vec!["no-such-host.invalid:3478".into()]);
        assert!(!keepalive_with(&client, &bad), "an unknown server: nothing sent, no wait");
    }

    #[test]
    #[ignore = "talks to real STUN servers on the internet"]
    fn real_servers() {
        let sock = UdpSocket::bind("0.0.0.0:0").unwrap();
        let a = public_addr(&sock, STUN_SERVERS, Duration::from_secs(3)).unwrap();
        println!("public address: {a}");
        assert!(!a.ip().is_private() && !a.ip().is_loopback());
    }
}
