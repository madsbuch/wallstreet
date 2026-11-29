//! Sync as it runs in the app: listening for the others, syncing with them in
//! rounds, pairing codes shown here, and checking the connection.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::Notify;

use super::diagnose::{self, Explained, Reason};
use super::discovery::{self, Discovery, Found};
use super::pairing::{self, Code};
use super::session::{self, CodeRole, Failure, Host};
use super::store;
use super::wire::{self, Intent};

/// How often devices sync on their own.
const ROUND: Duration = Duration::from_secs(60);
/// How long the connection check listens for the others.
const SEARCH: Duration = Duration::from_secs(3);
/// The longest one conversation may take; a device that stops answering is let go.
const SESSION: Duration = Duration::from_secs(300);

async fn bounded<T>(f: impl std::future::Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    tokio::time::timeout(SESSION, f).await.unwrap_or_else(|_| Err(Failure::Broken("the other device stopped answering".into())))
}

fn now() -> i64 {
    crate::ledger::now_unix() as i64
}

/// A pairing code this device shows.
#[derive(Debug, Clone)]
struct Shown {
    code: Code,
    text: String,
}

/// What became of the last attempt to sync with a device.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Last {
    Synced(i64),
    Failed(Reason),
}

#[derive(Default)]
struct Listening {
    port: Option<u16>,
    error: Option<String>,
}

pub struct Runtime {
    discovery: OnceLock<Discovery>,
    host: OnceLock<Arc<dyn Host>>,
    listening: Mutex<Listening>,
    shown: Mutex<Option<Shown>>,
    /// The last code this device joined by (or added a device by): who showed it.
    last_code: Mutex<Option<Code>>,
    last: Mutex<BTreeMap<String, Last>>,
    kick: Notify,
    round: tokio::sync::Mutex<()>,
}

impl Default for Runtime {
    fn default() -> Self {
        Runtime {
            discovery: OnceLock::new(),
            host: OnceLock::new(),
            listening: Mutex::default(),
            shown: Mutex::default(),
            last_code: Mutex::default(),
            last: Mutex::default(),
            kick: Notify::new(),
            round: tokio::sync::Mutex::new(()),
        }
    }
}

/// Bind the sync port on IPv4 and IPv6, falling back to any free port.
async fn bind() -> Result<(Vec<TcpListener>, u16), String> {
    for port in [discovery::SYNC_PORT, 0] {
        let Ok(v4) = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await else { continue };
        let Ok(p) = v4.local_addr().map(|a| a.port()) else { continue };
        let mut all = vec![v4];
        if let Ok(v6) = bind_v6(p) {
            all.push(v6);
        }
        return Ok((all, p));
    }
    Err("no port to listen on".into())
}

fn bind_v6(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    s.set_only_v6(true)?;
    s.set_reuse_address(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
    s.listen(16)?;
    TcpListener::from_std(s.into())
}

impl Runtime {
    fn host(&self) -> Result<&Arc<dyn Host>, String> {
        self.host.get().ok_or_else(|| match store::problem() {
            Some(p) => format!("Sync couldn't start on this device: {p}"),
            None => "Sync hasn't started yet.".to_string(),
        })
    }

    fn discovery(&self) -> Option<&Discovery> {
        self.discovery.get()
    }

    /// Sync without listening or rounds of its own: for one round in the
    /// background, while the app is closed.
    pub fn attach(&self, host: Arc<dyn Host>) {
        let _ = self.host.set(host);
        let _ = self.discovery.set(Discovery::start());
    }

    /// Something changed here: sync soon.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    /// Start syncing: listen, announce, and sync in rounds.
    // Spec: tandem.SYN-1, tandem.SYN-5
    pub fn start(self: &Arc<Self>, host: Arc<dyn Host>, data_dir: PathBuf) {
        let _ = self.host.set(host);
        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            let _ = me.discovery.set(Discovery::start());
            match bind().await {
                Ok((listeners, port)) => {
                    if let Ok(mut l) = me.listening.lock() {
                        l.port = Some(port);
                    }
                    for listener in listeners {
                        let me = me.clone();
                        tauri::async_runtime::spawn(async move { me.accept(listener).await });
                    }
                }
                Err(e) => {
                    if let Ok(mut l) = me.listening.lock() {
                        l.error = Some(e);
                    }
                }
            }
            me.announce();
            let rounds = me.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    rounds.round().await;
                    tokio::select! {
                        _ = tokio::time::sleep(ROUND) => {}
                        _ = rounds.kick.notified() => tokio::time::sleep(Duration::from_secs(2)).await,
                    }
                }
            });
            let beacon = me.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    if let Some(d) = beacon.discovery() {
                        d.broadcast();
                    }
                    if let Ok(h) = beacon.host() {
                        let mut c = h.db();
                        if let Ok(c) = c.as_deref_mut() {
                            let _ = store::write_marker(c, &data_dir.join(crate::db::FILE_NAME));
                            #[cfg(desktop)]
                            let _ = super::snapshots::keep(c, &data_dir, now());
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            });
        });
    }

    fn port(&self) -> Option<u16> {
        self.listening.lock().ok().and_then(|l| l.port)
    }

    /// (Re)announce this device, as it is now.
    fn announce(&self) {
        let (Ok(host), Some(d), Some(port)) = (self.host(), self.discovery(), self.port()) else { return };
        let Ok(mut c) = host.db() else { return };
        let (Ok(k), Ok(Some(dev))) = (store::clock(&mut c), store::device(&mut c)) else { return };
        drop(c);
        d.announce(&k.site, &session::collection_tag(&dev.collection), port);
        let pairing = self.shown.lock().ok().and_then(|s| s.as_ref().map(|s| pairing::tag(&s.code.t)));
        d.announce_pairing(&k.site, pairing.as_deref(), port);
    }

    async fn accept(self: Arc<Self>, listener: TcpListener) {
        while let Ok((stream, from)) = listener.accept().await {
            let me = self.clone();
            tauri::async_runtime::spawn(async move {
                let Ok(host) = me.host() else { return };
                let result = bounded(session::respond(host.as_ref(), stream)).await;
                match &result {
                    Ok(out) => {
                        me.record(out, Ok(()));
                        if out.joined {
                            me.after_join(None);
                        }
                    }
                    // Spec: DGN-5
                    Err(f) => crate::diagnostics::note_once("sync", &format!("from {}", from.ip()), format!("A device at {from} connected, and it went wrong: {f}.")),
                }
            });
        }
    }

    fn record(&self, out: &session::Outcome, result: Result<(), Reason>) {
        // Spec: DGN-5
        if result.is_ok() {
            if out.received.is_empty() && out.sent == 0 && !out.joined {
                crate::diagnostics::note_once("sync", &out.remote_key, format!("Synced with {}: nothing new either way.", out.remote_name));
            } else {
                crate::diagnostics::reset_once(&out.remote_key);
                crate::diagnostics::note("sync", out.summary());
            }
        }
        if let Ok(mut l) = self.last.lock() {
            l.insert(out.remote_key.clone(), match result {
                Ok(()) => Last::Synced(now()),
                Err(r) => Last::Failed(r),
            });
        }
        if let Ok(host) = self.host()
            && let Ok(mut c) = host.db()
            && result.is_ok()
        {
            let _ = store::note_sync(&mut c, &out.remote_key, &out.remote_device, now(), None);
        }
    }

    /// The addresses to try for each device of the collection, and for devices
    /// heard with the collection's tag that aren't known yet.
    fn targets(&self) -> Result<Vec<(Option<String>, Vec<SocketAddr>)>, String> {
        let host = self.host()?;
        let mut c = host.db()?;
        let me = store::device(&mut c)?.ok_or("no device")?;
        let site = store::clock(&mut c)?.site;
        let tag = session::collection_tag(&me.collection);
        let peers: BTreeMap<String, store::Peer> = store::peers(&mut c)?.into_iter().map(|p| (p.public_key.clone(), p)).collect();
        let members = store::members(&mut c)?;
        drop(c);
        let found: Vec<Found> = self.discovery().map(|d| d.found(&site)).unwrap_or_default();
        let mut used_sites = BTreeSet::new();
        let mut out = Vec::new();
        for m in members.iter().filter(|m| m.public_key != me.public_key) {
            let mut addrs: Vec<SocketAddr> = Vec::new();
            if let Some(p) = peers.get(&m.public_key) {
                for f in found.iter().filter(|f| f.site == p.device_id && f.pairing.is_none()) {
                    addrs.extend(&f.addrs);
                }
                used_sites.insert(p.device_id.clone());
                addrs.extend(p.address_list().iter().filter_map(|a| discovery::parse_addr(a)));
            }
            addrs.dedup();
            out.push((Some(m.public_key.clone()), addrs));
        }
        for f in found.iter().filter(|f| f.pairing.is_none() && f.collection.as_deref() == Some(tag.as_str()) && !used_sites.contains(&f.site)) {
            out.push((None, f.addrs.clone()));
        }
        Ok(out)
    }

    /// Sync with every device of the collection that can be reached.
    // Spec: tandem.SYN-1, tandem.SYN-2
    pub async fn round(&self) -> Vec<(String, Result<usize, Explained>)> {
        let _one_at_a_time = self.round.lock().await;
        let Ok(targets) = self.targets() else { return Vec::new() };
        let Ok(host) = self.host() else { return Vec::new() };
        let tag = {
            let Ok(mut c) = host.db() else { return Vec::new() };
            match store::device(&mut c) {
                Ok(Some(d)) => session::collection_tag(&d.collection),
                _ => return Vec::new(),
            }
        };
        let names: BTreeMap<String, String> = host
            .db()
            .ok()
            .and_then(|mut c| store::members(&mut c).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|m| (m.public_key, m.name))
            .collect();
        let mut results = Vec::new();
        let mut blocked = None;
        for (key, addrs) in targets {
            let name = key.as_ref().and_then(|k| names.get(k)).cloned().unwrap_or_else(|| "A device heard on the network".into());
            let mut detail = String::new();
            let result = match discovery::connect_any(&addrs).await {
                Ok((stream, addr)) => match bounded(session::initiate(host.as_ref(), stream, Intent::Sync { collection: tag.clone() }, key.as_deref(), None)).await {
                    Ok(out) => {
                        if let Ok(mut c) = host.db() {
                            let _ = store::note_addresses(&mut c, &out.remote_key, &out.remote_device, &[addr.to_string()]);
                        }
                        self.record(&out, Ok(()));
                        Ok((out.remote_key.clone(), out.applied))
                    }
                    Err(Failure::Restored) => {
                        self.announce();
                        detail = Failure::Restored.to_string();
                        Err(Reason::Broken)
                    }
                    Err(f) => {
                        detail = f.to_string();
                        Err(diagnose::of_failure(&f))
                    }
                },
                Err(errors) => {
                    let b = *blocked.get_or_insert_with(diagnose::local_network_blocked);
                    detail = if errors.is_empty() {
                        "no address known".into()
                    } else {
                        errors.iter().map(|(a, k)| format!("{a}: {k}")).collect::<Vec<_>>().join(", ")
                    };
                    Err(diagnose::of_connect(&errors, b, &diagnose::local_addresses()))
                }
            };
            if let Err(r) = &result {
                // Spec: DGN-5
                crate::diagnostics::note_once(
                    "sync",
                    key.as_deref().unwrap_or("unknown"),
                    format!("Couldn't sync with {name}: {} ({detail})", diagnose::explain(*r).says),
                );
            }
            match (result, key) {
                (Ok((k, n)), _) => results.push((k, Ok(n))),
                (Err(r), Some(k)) => {
                    if let Ok(mut l) = self.last.lock() {
                        l.insert(k.clone(), Last::Failed(r));
                    }
                    if let Ok(mut c) = host.db() {
                        let _ = store::note_sync(&mut c, &k, "", now(), Some(explain_text(r)));
                    }
                    results.push((k, Err(diagnose::explain(r))));
                }
                (Err(_), None) => {}
            }
        }
        results
    }

    // -----------------------------------------------------------------------
    // Pairing
    // -----------------------------------------------------------------------

    /// Show a pairing code: for another device to join this one's collection
    /// (`Invite`), or for this device to join the other's (`Join`).
    // Spec: tandem.SYN-9, tandem.SYN-21, tandem.SYN-25
    pub fn show_code(&self, role: CodeRole) -> Result<ShownCode, String> {
        let host = self.host()?;
        let port = self.port().ok_or_else(|| explain_text(Reason::NotListening).to_string())?;
        let key = {
            let mut c = host.db()?;
            store::device(&mut c)?.ok_or("no device")?.public_key
        };
        let mut addrs: Vec<String> = diagnose::local_addresses()
            .into_iter()
            .filter(|l| l.ip.is_ipv4() || !matches!(l.ip, std::net::IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80))
            .map(|l| SocketAddr::new(l.ip, port).to_string())
            .collect();
        addrs.truncate(6);
        let code = Code { v: 1, f: wire::flavour().into(), r: role, t: pairing::new_token(), k: key, a: addrs, n: host.name(), e: now() + pairing::LIFETIME_SECS };
        let text = pairing::encode(&code);
        let shown = ShownCode { svg: pairing::qr_svg(&text)?, text: text.clone(), expires_at: code.e, role };
        crate::diagnostics::note(
            "sync",
            format!(
                "Showing a pairing code, for {}, at {}.",
                if role == CodeRole::Invite { "another device to join this one" } else { "this device to join another" },
                code.a.join(", ")
            ),
        );
        if let Ok(mut s) = self.shown.lock() {
            *s = Some(Shown { code, text });
        }
        self.announce();
        Ok(shown)
    }

    pub fn cancel_code(&self) {
        if let Ok(mut s) = self.shown.lock() {
            *s = None;
        }
        self.announce();
    }

    /// The code shown here, if still good.
    pub fn shown_code(&self) -> Option<ShownCode> {
        let s = self.shown.lock().ok()?.clone()?;
        if s.code.e <= now() {
            return None;
        }
        Some(ShownCode { svg: pairing::qr_svg(&s.text).ok()?, text: s.text, expires_at: s.code.e, role: s.code.r })
    }

    /// Use the code shown here, once.
    pub fn take_code(&self, token: &str) -> Option<CodeRole> {
        let mut s = self.shown.lock().ok()?;
        let shown = s.as_ref()?;
        if shown.code.t != token || shown.code.e <= now() {
            return None;
        }
        let role = shown.code.r;
        crate::diagnostics::note("sync", "The pairing code shown here was used.");
        if let Ok(mut l) = self.last_code.lock() {
            *l = Some(shown.code.clone());
        }
        *s = None;
        Some(role)
    }

    /// Use a code another device shows.
    // Spec: tandem.SYN-9, tandem.SYN-21, tandem.SYN-22, tandem.SYN-24
    pub async fn use_code(&self, text: &str) -> Result<UsedCode, Explained> {
        let code = pairing::decode(text, now()).map_err(|_| diagnose::explain(Reason::CodeUsed))?;
        if let Ok(mut l) = self.last_code.lock() {
            *l = Some(code.clone());
        }
        let host = self.host().map_err(|_| diagnose::explain(Reason::NotListening))?;
        let site = host.db().ok().and_then(|mut c| store::clock(&mut c).ok()).map(|k| k.site).unwrap_or_default();
        // Where the code says, and wherever the device announces its code's tag nearby.
        let ptag = pairing::tag(&code.t);
        let mut addrs: Vec<SocketAddr> = self
            .discovery()
            .map(|d| d.found(&site))
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f.pairing.as_deref() == Some(ptag.as_str()))
            .flat_map(|f| f.addrs)
            .collect();
        addrs.extend(code.a.iter().filter_map(|a| discovery::parse_addr(a)));
        addrs.dedup();
        let (stream, _) = match discovery::connect_any(&addrs).await {
            Ok(s) => s,
            Err(errors) => {
                let r = diagnose::of_connect(&errors, diagnose::local_network_blocked(), &diagnose::local_addresses());
                let tried: Vec<String> = errors.iter().map(|(a, k)| format!("{a}: {k}")).collect();
                // Spec: DGN-5
                crate::diagnostics::note("sync", format!("Couldn't reach {}, whose pairing code was used: {} ({})", code.n, diagnose::explain(r).says, tried.join(", ")));
                return Err(diagnose::explain(r));
            }
        };
        let out = match bounded(session::initiate(host.as_ref(), stream, Intent::Pair { token: code.t.clone() }, Some(&code.k), Some(code.r))).await {
            Ok(out) => out,
            Err(f) => {
                crate::diagnostics::note("sync", format!("Pairing with {} by its code failed: {f}.", code.n));
                return Err(diagnose::explain(diagnose::of_failure(&f)));
            }
        };
        self.record(&out, Ok(()));
        if out.joined {
            self.after_join(Some(&out));
        }
        self.kick();
        Ok(UsedCode { joined: out.joined, name: out.remote_name })
    }

    fn after_join(&self, _out: Option<&session::Outcome>) {
        if let Ok(mut l) = self.last.lock() {
            l.clear();
        }
        self.announce();
    }

    /// What using `text` would do here, for the user to agree to first.
    pub fn read_code(&self, text: &str) -> Result<CodePreview, String> {
        let code = pairing::decode(text, now())?;
        let has_data = match self.host() {
            Ok(h) => {
                let mut c = h.db()?;
                has_data(&mut c)?
            }
            Err(_) => false,
        };
        Ok(CodePreview { name: code.n, role: code.r, replaces_data: code.r == CodeRole::Invite && has_data, expires_at: code.e })
    }

    // -----------------------------------------------------------------------
    // Status and the connection check
    // -----------------------------------------------------------------------

    pub fn status(&self) -> Result<Status, String> {
        let host = self.host()?;
        let mut c = host.db()?;
        let me = store::device(&mut c)?.ok_or("no device")?;
        let peers: BTreeMap<String, store::Peer> = store::peers(&mut c)?.into_iter().map(|p| (p.public_key.clone(), p)).collect();
        let last = self.last.lock().map(|l| l.clone()).unwrap_or_default();
        let devices = store::members(&mut c)?
            .into_iter()
            .map(|m| {
                let p = peers.get(&m.public_key);
                DeviceView {
                    this_device: m.public_key == me.public_key,
                    short: m.public_key.chars().take(6).collect(),
                    last_synced: p.and_then(|p| p.last_synced),
                    last_reached_us: p.and_then(|p| p.last_reached_us),
                    problem: match last.get(&m.public_key) {
                        Some(Last::Failed(r)) => Some(diagnose::explain(*r)),
                        _ => None,
                    },
                    key: m.public_key,
                    name: m.name,
                }
            })
            .collect();
        let has_data = has_data(&mut c)?;
        drop(c);
        let listening = self.listening.lock().map(|l| (l.port, l.error.clone())).unwrap_or((None, None));
        Ok(Status { name: host.name(), devices, port: listening.0, has_data, shown: self.shown_code() })
    }

    /// Check the connection: this device's addresses, whether sync listens, which
    /// devices of the collection answer the search, and whether each device
    /// there's an address for can be reached; then what stands in the way.
    // Spec: tandem.SYN-23, tandem.SYN-28, tandem.SYN-29
    pub async fn check(&self) -> Result<Check, String> {
        let host = self.host()?;
        if let Some(d) = self.discovery() {
            d.broadcast();
        }
        tokio::time::sleep(SEARCH).await;
        let locals = diagnose::local_addresses();
        let blocked = diagnose::local_network_blocked();
        let (port, listen_error) = self.listening.lock().map(|l| (l.port, l.error.clone())).unwrap_or((None, None));
        let (me, site, members, peers) = {
            let mut c = host.db()?;
            let me = store::device(&mut c)?.ok_or("no device")?;
            let site = store::clock(&mut c)?.site;
            let peers: BTreeMap<String, store::Peer> = store::peers(&mut c)?.into_iter().map(|p| (p.public_key.clone(), p)).collect();
            (me, site, store::members(&mut c)?, peers)
        };
        let tag = session::collection_tag(&me.collection);
        let found: Vec<Found> = self.discovery().map(|d| d.found(&site)).unwrap_or_default();
        let ours: Vec<&Found> = found.iter().filter(|f| f.collection.as_deref() == Some(tag.as_str()) && f.pairing.is_none()).collect();

        let mut devices = Vec::new();
        let mut targets: Vec<(String, String, Vec<SocketAddr>, &'static str)> = Vec::new();
        for m in members.iter().filter(|m| m.public_key != me.public_key) {
            let p = peers.get(&m.public_key);
            let mut addrs: Vec<SocketAddr> = p.map(|p| p.address_list().iter().filter_map(|a| discovery::parse_addr(a)).collect()).unwrap_or_default();
            if let Some(p) = p {
                for f in ours.iter().filter(|f| f.site == p.device_id) {
                    addrs.extend(&f.addrs);
                }
            }
            addrs.dedup();
            targets.push((m.public_key.clone(), m.name.clone(), addrs, "collection"));
        }
        let last_code = self.last_code.lock().ok().and_then(|l| l.clone());
        if let Some(code) = &last_code
            && code.k != me.public_key
            && !members.iter().any(|m| m.public_key == code.k)
        {
            targets.push((code.k.clone(), code.n.clone(), code.a.iter().filter_map(|a| discovery::parse_addr(a)).collect(), "lastCode"));
        }
        let mut problems: BTreeMap<Reason, Vec<String>> = BTreeMap::new();
        if blocked {
            problems.entry(Reason::Blocked).or_default();
        }
        if port.is_none() {
            problems.entry(Reason::NotListening).or_default();
        }
        for (key, name, addrs, kind) in targets {
            let answered = peers.get(&key).is_some_and(|p| ours.iter().any(|f| f.site == p.device_id));
            let reason = if addrs.is_empty() {
                Some(Reason::NoAddress)
            } else {
                match discovery::connect_any(&addrs).await {
                    Ok((stream, _)) => match bounded(session::initiate(host.as_ref(), stream, Intent::Check, Some(&key), None)).await {
                        Ok(_) => None,
                        Err(f) => Some(diagnose::of_failure(&f)),
                    },
                    Err(errors) => Some(diagnose::of_connect(&errors, blocked, &locals)),
                }
            };
            if let Some(r) = reason {
                problems.entry(r).or_default().push(name.clone());
            }
            let p = peers.get(&key);
            devices.push(DeviceCheck {
                name,
                kind,
                addresses: addrs.iter().map(|a| a.to_string()).collect(),
                answered_search: answered,
                reached: reason.is_none(),
                reason,
                last_synced: p.and_then(|p| p.last_synced),
                last_reached_us: p.and_then(|p| p.last_reached_us),
            });
        }
        let answering = ours
            .iter()
            .map(|f| {
                peers
                    .values()
                    .find(|p| p.device_id == f.site)
                    .and_then(|p| members.iter().find(|m| m.public_key == p.public_key))
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| "A device of this collection not yet seen here".into())
            })
            .collect();
        Ok(Check {
            addresses: locals.iter().map(|l| format!("{} ({})", l.ip, l.interface)).collect(),
            port,
            listen_error,
            answering,
            devices,
            problems: problems.into_iter().map(|(r, devices)| Problem { explained: diagnose::explain(r), devices }).collect(),
        })
    }
}

fn explain_text(r: Reason) -> &'static str {
    diagnose::explain(r).says
}

/// Whether this device holds data of its own (anything but its own entry among
/// the collection's devices).
pub fn has_data(c: &mut diesel::sqlite::SqliteConnection) -> Result<bool, String> {
    use diesel::prelude::*;
    #[derive(QueryableByName)]
    struct N {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        n: i64,
    }
    for t in store::synced_tables(c)? {
        if t.name == "tandem_members" {
            continue;
        }
        let n: N = diesel::sql_query(format!("SELECT count(*) AS n FROM \"{}\"", t.name.replace('"', "\"\""))).get_result(c).map_err(|e| e.to_string())?;
        if n.n > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownCode {
    pub text: String,
    pub svg: String,
    pub expires_at: i64,
    pub role: CodeRole,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodePreview {
    pub name: String,
    pub role: CodeRole,
    /// Using the code replaces this device's data with the collection's.
    pub replaces_data: bool,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedCode {
    pub joined: bool,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub key: String,
    pub short: String,
    pub name: String,
    pub this_device: bool,
    pub last_synced: Option<i64>,
    pub last_reached_us: Option<i64>,
    pub problem: Option<Explained>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub name: String,
    pub devices: Vec<DeviceView>,
    pub port: Option<u16>,
    pub has_data: bool,
    pub shown: Option<ShownCode>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCheck {
    pub name: String,
    /// "collection", or "lastCode" for the device whose code was last used.
    pub kind: &'static str,
    pub addresses: Vec<String>,
    pub answered_search: bool,
    pub reached: bool,
    pub reason: Option<Reason>,
    pub last_synced: Option<i64>,
    pub last_reached_us: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub explained: Explained,
    pub devices: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub addresses: Vec<String>,
    pub port: Option<u16>,
    pub listen_error: Option<String>,
    pub answering: Vec<String>,
    pub devices: Vec<DeviceCheck>,
    pub problems: Vec<Problem>,
}
