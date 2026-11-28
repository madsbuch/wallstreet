//! How devices find each other: each announces itself by mDNS (its sync port
//! and its collection's tag) and by UDP broadcast, and looks for the others.
//! A device is then tried at every address it announced, all at once.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ScopedIp, ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::net::TcpStream;

use super::wire;

/// The TCP port sync listens on, when it is free.
pub const SYNC_PORT: u16 = 47391;
/// The UDP port of the broadcast.
pub const BROADCAST_PORT: u16 = 47390;
/// How long one address gets to answer.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// A device not heard from for this long is forgotten.
const FORGET_SECS: i64 = 10 * 60;

/// The mDNS service type: development and release builds look for different ones.
// Spec: tandem.SYN-19
pub fn service_type() -> String {
    if wire::flavour() == "dev" { "_wallstreet-dev._tcp.local.".into() } else { "_wallstreet._tcp.local.".into() }
}

/// A device heard on the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its device id.
    pub site: String,
    /// Its collection's tag.
    pub collection: Option<String>,
    /// The tag of the pairing code it is showing.
    pub pairing: Option<String>,
    pub addrs: Vec<SocketAddr>,
    pub seen: i64,
}

fn now() -> i64 {
    crate::ledger::now_unix() as i64
}

fn socket_addr(ip: &ScopedIp, port: u16) -> SocketAddr {
    match ip {
        ScopedIp::V4(v4) => SocketAddr::new(IpAddr::V4(*v4.addr()), port),
        ScopedIp::V6(v6) => SocketAddr::V6(SocketAddrV6::new(*v6.addr(), port, 0, v6.scope_id().index)),
        other => SocketAddr::new(other.to_ip_addr(), port),
    }
}

#[derive(Default)]
struct Announced {
    service: Option<String>,
    pairing: Option<String>,
}

pub struct Discovery {
    found: Arc<Mutex<BTreeMap<String, Found>>>,
    mdns: Option<ServiceDaemon>,
    announced: Mutex<Announced>,
    /// What the broadcast says: (site, collection tag, port, pairing tag).
    says: Arc<Mutex<Option<(String, String, u16, Option<String>)>>>,
}

fn note(found: &Mutex<BTreeMap<String, Found>>, f: Found) {
    if let Ok(mut m) = found.lock() {
        let key = match &f.pairing {
            Some(p) => format!("pair:{p}:{}", f.site),
            None => f.site.clone(),
        };
        let entry = m.entry(key).or_insert_with(|| Found { addrs: Vec::new(), ..f.clone() });
        for a in &f.addrs {
            if !entry.addrs.contains(a) {
                entry.addrs.push(*a);
            }
        }
        entry.collection = f.collection.or(entry.collection.take());
        entry.seen = f.seen;
        let cutoff = now() - FORGET_SECS;
        m.retain(|_, v| v.seen >= cutoff);
    }
}

impl Discovery {
    /// Start looking for the others.
    // Spec: tandem.SYN-5
    pub fn start() -> Discovery {
        let found: Arc<Mutex<BTreeMap<String, Found>>> = Arc::default();
        let mdns = ServiceDaemon::new().ok();
        if let Some(d) = &mdns
            && let Ok(rx) = d.browse(&service_type())
        {
            let found = found.clone();
            std::thread::spawn(move || {
                while let Ok(ev) = rx.recv() {
                    if let ServiceEvent::ServiceResolved(s) = ev {
                        let Some(site) = s.get_property_val_str("d").map(String::from) else { continue };
                        let addrs = s.get_addresses().iter().map(|ip| socket_addr(ip, s.get_port())).collect();
                        note(&found, Found {
                            site,
                            collection: s.get_property_val_str("c").map(String::from),
                            pairing: s.get_property_val_str("p").map(String::from),
                            addrs,
                            seen: now(),
                        });
                    }
                }
            });
        }
        let says: Arc<Mutex<Option<(String, String, u16, Option<String>)>>> = Arc::default();
        listen_broadcast(found.clone(), says.clone());
        Discovery { found, mdns, announced: Mutex::default(), says }
    }

    /// Announce this device: its id, its collection's tag and its sync port.
    // Spec: tandem.SYN-5, tandem.SYN-6
    pub fn announce(&self, site: &str, collection_tag: &str, port: u16) {
        if let Ok(mut s) = self.says.lock() {
            let pairing = s.as_ref().and_then(|x| x.3.clone());
            *s = Some((site.into(), collection_tag.into(), port, pairing));
        }
        let Some(d) = &self.mdns else { return };
        let Ok(mut a) = self.announced.lock() else { return };
        if let Some(old) = a.service.take() {
            let _ = d.unregister(&old);
        }
        let props = [("d", site), ("c", collection_tag)];
        if let Ok(info) = ServiceInfo::new(&service_type(), site, &format!("{site}.local."), "", port, &props[..]) {
            let info = info.enable_addr_auto();
            a.service = Some(info.get_fullname().to_string());
            let _ = d.register(info);
        }
        self.broadcast();
    }

    /// Announce, beside this device, the tag of the pairing code it shows (`None`
    /// once the code is gone).
    // Spec: tandem.SYN-25
    pub fn announce_pairing(&self, site: &str, tag: Option<&str>, port: u16) {
        if let Ok(mut s) = self.says.lock()
            && let Some(x) = s.as_mut()
        {
            x.3 = tag.map(String::from);
        }
        let Some(d) = &self.mdns else { return };
        let Ok(mut a) = self.announced.lock() else { return };
        if let Some(old) = a.pairing.take() {
            let _ = d.unregister(&old);
        }
        if let Some(tag) = tag {
            let name = format!("pair-{tag}");
            let props = [("d", site), ("p", tag)];
            if let Ok(info) = ServiceInfo::new(&service_type(), &name, &format!("{site}.local."), "", port, &props[..]) {
                let info = info.enable_addr_auto();
                a.pairing = Some(info.get_fullname().to_string());
                let _ = d.register(info);
            }
        }
        self.broadcast();
    }

    /// Say where this device is, once, by UDP broadcast.
    pub fn broadcast(&self) {
        let Some((site, tag, port, pairing)) = self.says.lock().ok().and_then(|s| s.clone()) else { return };
        let mut msg = format!("WSYNC1 {} {site} {port} c={tag}", wire::flavour());
        if let Some(p) = pairing {
            msg.push_str(&format!(" p={p}"));
        }
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return };
        let _ = sock.set_broadcast(true);
        let mut targets = vec![Ipv4Addr::BROADCAST];
        for i in if_addrs::get_if_addrs().unwrap_or_default() {
            if let if_addrs::IfAddr::V4(a) = &i.addr
                && let Some(b) = a.broadcast
                && !i.is_loopback()
            {
                targets.push(b);
            }
        }
        for t in targets {
            let _ = sock.send_to(msg.as_bytes(), (t, BROADCAST_PORT));
        }
    }

    /// The devices heard lately, this one left out.
    pub fn found(&self, own_site: &str) -> Vec<Found> {
        self.found.lock().map(|m| m.values().filter(|f| f.site != own_site).cloned().collect()).unwrap_or_default()
    }
}

fn listen_broadcast(found: Arc<Mutex<BTreeMap<String, Found>>>, says: Arc<Mutex<Option<(String, String, u16, Option<String>)>>>) {
    use socket2::{Domain, Protocol, Socket, Type};
    let sock = (|| -> std::io::Result<UdpSocket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_reuse_address(true)?;
        #[cfg(unix)]
        s.set_reuse_port(true)?;
        s.set_broadcast(true)?;
        s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, BROADCAST_PORT)).into())?;
        Ok(s.into())
    })();
    let Ok(sock) = sock else { return };
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        while let Ok((n, from)) = sock.recv_from(&mut buf) {
            let text = String::from_utf8_lossy(&buf[..n]).to_string();
            let mut parts = text.split_whitespace();
            if parts.next() != Some("WSYNC1") || parts.next() != Some(wire::flavour()) {
                continue;
            }
            let (Some(site), Some(port)) = (parts.next(), parts.next().and_then(|p| p.parse::<u16>().ok())) else { continue };
            if says.lock().ok().and_then(|s| s.as_ref().map(|x| x.0 == site)).unwrap_or(false) {
                continue;
            }
            let mut collection = None;
            let mut pairing = None;
            for p in parts {
                if let Some(c) = p.strip_prefix("c=") {
                    collection = Some(c.to_string());
                } else if let Some(t) = p.strip_prefix("p=") {
                    pairing = Some(t.to_string());
                }
            }
            let addr = SocketAddr::new(from.ip(), port);
            note(&found, Found { site: site.into(), collection: collection.clone(), pairing: None, addrs: vec![addr], seen: now() });
            if pairing.is_some() {
                note(&found, Found { site: site.into(), collection, pairing, addrs: vec![addr], seen: now() });
            }
        }
    });
}

/// Connect to whichever of `addrs` answers first, trying them all at once.
/// Straight to the device: nothing of the collection passes through a server.
// Spec: tandem.SYN-5, tandem.SYN-4
pub async fn connect_any(addrs: &[SocketAddr]) -> Result<(TcpStream, SocketAddr), Vec<(SocketAddr, ErrorKind)>> {
    let mut set = tokio::task::JoinSet::new();
    for a in addrs.iter().copied() {
        set.spawn(async move {
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(a)).await {
                Ok(Ok(s)) => Ok((s, a)),
                Ok(Err(e)) => Err((a, e.kind())),
                Err(_) => Err((a, ErrorKind::TimedOut)),
            }
        });
    }
    let mut errors = Vec::new();
    while let Some(r) = set.join_next().await {
        match r {
            Ok(Ok(won)) => {
                set.abort_all();
                return Ok(won);
            }
            Ok(Err(e)) => errors.push(e),
            Err(_) => {}
        }
    }
    Err(errors)
}

/// Parse a remembered "ip:port" (IPv6 with its scope, as Rust writes it).
pub fn parse_addr(s: &str) -> Option<SocketAddr> {
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: tandem.SYN-5
    #[test]
    fn the_first_address_that_answers_wins() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let good = listener.local_addr().unwrap();
            let closed = {
                let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                l.local_addr().unwrap()
            };
            let (_, won) = connect_any(&[closed, good]).await.unwrap();
            assert_eq!(won, good);
            let errs = connect_any(&[closed]).await.unwrap_err();
            assert_eq!(errs, vec![(closed, ErrorKind::ConnectionRefused)]);
        });
    }

    #[test]
    fn found_devices_gather_their_addresses() {
        let found = Mutex::new(BTreeMap::new());
        let a: SocketAddr = "192.168.1.2:1".parse().unwrap();
        let b: SocketAddr = "[fe80::1%2]:1".parse().unwrap();
        note(&found, Found { site: "s".into(), collection: Some("c".into()), pairing: None, addrs: vec![a], seen: now() });
        note(&found, Found { site: "s".into(), collection: None, pairing: None, addrs: vec![b], seen: now() });
        let m = found.lock().unwrap();
        assert_eq!(m["s"].addrs, vec![a, b]);
        assert_eq!(m["s"].collection.as_deref(), Some("c"));
        assert_eq!(parse_addr(&b.to_string()), Some(b));
    }
}
