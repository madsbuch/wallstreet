//! One conversation between two devices over the channel: who they are, whether
//! they let each other in, pairing, and each pulling the other's changes.

use std::sync::MutexGuard;

use diesel::sqlite::SqliteConnection;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};

use super::store::{self, Change};
use super::wire::{self, Channel, Hello, Intent, Msg, Refusal};

pub const PROTO: u32 = 1;
/// Changes per message.
const BATCH: i64 = 500;

/// Who joins when a pairing code is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodeRole {
    /// The device showing the code is of the collection; the one scanning it joins.
    Invite,
    /// The device showing the code joins the collection of the one scanning it.
    Join,
}

/// What sync needs of the app around it.
pub trait Host: Send + Sync {
    fn db(&self) -> Result<MutexGuard<'_, SqliteConnection>, String>;
    /// Merge changes from another device, and refresh what the app keeps in memory.
    fn apply(&self, changes: &[Change]) -> Result<usize, String>;
    /// Save a complete copy of the database, then empty it to receive `collection`.
    fn replace(&self, collection: &str) -> Result<(), String>;
    /// This device's name, as the others show it.
    fn name(&self) -> String;
    /// A pairing code shown here with this token, if there is one that hasn't
    /// been used or expired; using it ends it.
    fn take_code(&self, token: &str) -> Option<CodeRole>;
    fn now(&self) -> i64;
}

/// Why a conversation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The other device turned this one away.
    Refused(Refusal),
    /// The other device isn't of this collection.
    NotMember,
    /// The device that answered isn't the one whose code was scanned.
    WrongDevice,
    /// This database was restored from an older copy; it starts over.
    Restored,
    /// The connection or the protocol broke.
    Broken(String),
}

impl From<String> for Failure {
    fn from(s: String) -> Self {
        Failure::Broken(s)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Refused(Refusal::NotMember) => write!(f, "the other device doesn't count this one as of its collection"),
            Failure::Refused(Refusal::Schema) => write!(f, "the two devices run different versions of Wallstreet"),
            Failure::Refused(Refusal::BadCode) => write!(f, "the pairing code was used already or has expired"),
            Failure::NotMember => write!(f, "the device that answered isn't of this collection"),
            Failure::WrongDevice => write!(f, "the device that answered isn't the one that showed the code"),
            Failure::Restored => write!(f, "this database was restored from an older copy; it syncs from scratch"),
            Failure::Broken(e) => write!(f, "{e}"),
        }
    }
}

/// What a conversation did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub remote_key: String,
    pub remote_device: String,
    pub remote_name: String,
    /// Changes received that changed something here.
    pub applied: usize,
    /// Changes received, by table: (rows, of which deletions).
    pub received: std::collections::BTreeMap<String, (usize, usize)>,
    /// Where this device pulled from, by the other's change numbers.
    pub pulled_since: i64,
    pub sent: usize,
    /// This device joined the other's collection.
    pub joined: bool,
}

impl Outcome {
    /// What the conversation did, in a line for the diagnostics log.
    pub fn summary(&self) -> String {
        let total: usize = self.received.values().map(|t| t.0).sum();
        let tables: Vec<String> = self
            .received
            .iter()
            .map(|(t, (n, d))| if *d > 0 { format!("{t} {n} ({d} deleted)") } else { format!("{t} {n}") })
            .collect();
        let short: String = self.remote_key.chars().take(6).collect();
        format!(
            "{}{} ({short}, device {}): received {total} changes since its change {}{}, {} of them new here; sent {}.",
            if self.joined { "Joined " } else { "Synced with " },
            self.remote_name,
            self.remote_device.chars().take(8).collect::<String>(),
            self.pulled_since,
            if tables.is_empty() { String::new() } else { format!(" ({})", tables.join(", ")) },
            self.applied,
            self.sent,
        )
    }
}

/// The newest migration run on this database.
pub fn schema(c: &mut SqliteConnection) -> Result<String, String> {
    use diesel_migrations::MigrationHarness;
    let applied = c.applied_migrations().map_err(|e| e.to_string())?;
    Ok(applied.iter().map(|v| v.to_string()).max().unwrap_or_default())
}

/// The tag a collection is named by on the network: derived from its id, never
/// the id itself.
// Spec: tandem.SYN-6
pub fn collection_tag(collection: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("wallstreet-collection/{}/{collection}", wire::flavour()).as_bytes());
    wire::hex(&h[..8])
}

fn hello(host: &dyn Host, intent: Intent, remote_key: &str, remote_device: Option<&str>) -> Result<Hello, String> {
    let mut c = host.db()?;
    let k = store::clock(&mut c)?;
    let pulled_you = match remote_device {
        Some(d) => Some((d.to_string(), store::pulled(&mut c, remote_key, d)?)),
        None => store::peer(&mut c, remote_key)?.map(|p| (p.device_id, p.pulled_seq)),
    };
    Ok(Hello { proto: PROTO, schema: schema(&mut c)?, device: k.site, name: host.name(), intent, pulled_you })
}

/// The other says how far it pulled from this device: a database that has lost
/// changes since was restored from an older copy.
fn check_restored(host: &dyn Host, theirs: &Hello) -> Result<(), Failure> {
    if let Some((site, seq)) = &theirs.pulled_you {
        let mut c = host.db()?;
        if store::restored_by_peer(&mut c, site, *seq)? {
            // Spec: DGN-5
            crate::diagnostics::note(
                "sync",
                format!("{} had seen change {seq} of this device, which has only got to {}: this database is an older copy, and syncs from scratch under a new id.", theirs.name, store::clock(&mut c)?.seq),
            );
            store::start_over(&mut c)?;
            return Err(Failure::Restored);
        }
    }
    Ok(())
}

async fn expect_hello<S: AsyncRead + AsyncWrite + Unpin>(ch: &mut Channel<S>) -> Result<Hello, Failure> {
    match ch.recv().await? {
        Msg::Hello(h) => Ok(h),
        Msg::Refused { reason } => Err(Failure::Refused(reason)),
        other => Err(Failure::Broken(format!("expected a hello, got {other:?}"))),
    }
}

/// Send this device's changes the other hasn't pulled.
async fn serve_pull<S: AsyncRead + AsyncWrite + Unpin>(host: &dyn Host, ch: &mut Channel<S>) -> Result<usize, Failure> {
    let Msg::Pull { since } = ch.recv().await? else {
        return Err(Failure::Broken("expected a pull".into()));
    };
    let mut since = since;
    let mut sent = 0;
    loop {
        let (changes, upto, more) = {
            let mut c = host.db()?;
            store::export(&mut c, since, BATCH)?
        };
        sent += changes.len();
        ch.send(&Msg::Changes { changes, upto, more }).await?;
        since = upto;
        if !more {
            return Ok(sent);
        }
    }
}

/// Pull the other's changes since this device last did, and merge them.
async fn pull<S: AsyncRead + AsyncWrite + Unpin>(host: &dyn Host, ch: &mut Channel<S>, key: &str, device: &str, out: &mut Outcome) -> Result<(), Failure> {
    let since = {
        let mut c = host.db()?;
        store::pulled(&mut c, key, device)?
    };
    out.pulled_since = since;
    ch.send(&Msg::Pull { since }).await?;
    loop {
        let Msg::Changes { changes, upto, more } = ch.recv().await? else {
            return Err(Failure::Broken("expected changes".into()));
        };
        // Spec: DGN-5
        for c in &changes {
            let t = out.received.entry(c.tbl.clone()).or_default();
            t.0 += 1;
            t.1 += usize::from(c.deleted);
        }
        out.applied += host.apply(&changes)?;
        {
            let mut c = host.db()?;
            store::set_pulled(&mut c, key, device, upto)?;
        }
        if !more {
            return Ok(());
        }
    }
}

/// Talk to a device this one connected to.
///
/// `expect_key` is the key a scanned pairing code named; `role` is that code's.
// Spec: tandem.SYN-1, tandem.SYN-2, tandem.SYN-8, tandem.SYN-9, tandem.SYN-22
pub async fn initiate<S: AsyncRead + AsyncWrite + Unpin>(
    host: &dyn Host,
    stream: S,
    intent: Intent,
    expect_key: Option<&str>,
    role: Option<CodeRole>,
) -> Result<Outcome, Failure> {
    let (secret, collection) = {
        let mut c = host.db()?;
        let d = store::device(&mut c)?.ok_or_else(|| Failure::Broken("this device has no key yet".into()))?;
        (d.secret_key, d.collection)
    };
    let mut ch = wire::initiate(stream, &secret, wire::flavour()).await?;
    let key = ch.remote_key.clone();
    if expect_key.is_some_and(|k| k != key) {
        return Err(Failure::WrongDevice);
    }
    let mine = hello(host, intent.clone(), &key, None)?;
    ch.send(&Msg::Hello(mine.clone())).await?;
    let theirs = expect_hello(&mut ch).await?;
    if theirs.schema != mine.schema {
        return Err(Failure::Refused(Refusal::Schema));
    }
    check_restored(host, &theirs)?;
    let mut out = Outcome { remote_key: key.clone(), remote_device: theirs.device.clone(), remote_name: theirs.name.clone(), ..Default::default() };
    match (&intent, role) {
        (Intent::Check, _) => {
            ch.send(&Msg::Bye).await?;
            return Ok(out);
        }
        (Intent::Sync { .. }, _) => {
            let mut c = host.db()?;
            if !store::is_member(&mut c, &key)? {
                return Err(Failure::NotMember);
            }
        }
        (Intent::Pair { .. }, Some(CodeRole::Invite)) => {
            // The other device is of the collection; this one joins it.
            let Msg::Welcome { collection: theirs_c } = ch.recv().await? else {
                return Err(Failure::Broken("expected a welcome".into()));
            };
            host.replace(&theirs_c)?;
            out.joined = true;
        }
        (Intent::Pair { .. }, _) => {
            // The other device joins this one's collection.
            {
                let mut c = host.db()?;
                store::add_member(&mut c, &key, &theirs.name, host.now())?;
            }
            ch.send(&Msg::Welcome { collection }).await?;
        }
    }
    // After joining, this device has a new id; the other learns of it as it pulls.
    let device = theirs.device.clone();
    pull(host, &mut ch, &key, &device, &mut out).await?;
    out.sent = serve_pull(host, &mut ch).await?;
    ch.send(&Msg::Bye).await?;
    let _ = ch.recv().await;
    Ok(out)
}

/// Talk to a device that connected to this one.
// Spec: tandem.SYN-1, tandem.SYN-8, tandem.SYN-9, tandem.SYN-22, tandem.SYN-28
pub async fn respond<S: AsyncRead + AsyncWrite + Unpin>(host: &dyn Host, stream: S) -> Result<Outcome, Failure> {
    let (secret, collection) = {
        let mut c = host.db()?;
        let d = store::device(&mut c)?.ok_or_else(|| Failure::Broken("this device has no key yet".into()))?;
        (d.secret_key, d.collection)
    };
    let mut ch = wire::respond(stream, &secret, wire::flavour()).await?;
    let key = ch.remote_key.clone();
    let theirs = expect_hello(&mut ch).await?;
    let schema = {
        let mut c = host.db()?;
        schema(&mut c)?
    };
    if theirs.schema != schema {
        ch.send(&Msg::Refused { reason: Refusal::Schema }).await?;
        return Err(Failure::Refused(Refusal::Schema));
    }
    let member = {
        let mut c = host.db()?;
        store::is_member(&mut c, &key)?
    };
    let role = match &theirs.intent {
        Intent::Pair { token } => match host.take_code(token) {
            Some(r) => Some(r),
            None => {
                ch.send(&Msg::Refused { reason: Refusal::BadCode }).await?;
                return Err(Failure::Refused(Refusal::BadCode));
            }
        },
        Intent::Sync { collection: tag } if member && *tag == collection_tag(&collection) => None,
        Intent::Check if member => None,
        _ => {
            ch.send(&Msg::Refused { reason: Refusal::NotMember }).await?;
            return Err(Failure::NotMember);
        }
    };
    if member {
        let mut c = host.db()?;
        store::note_reached_us(&mut c, &key, &theirs.device, host.now())?;
    }
    let mine = hello(host, Intent::Check, &key, Some(&theirs.device))?;
    ch.send(&Msg::Hello(mine)).await?;
    check_restored(host, &theirs)?;
    let mut out = Outcome { remote_key: key.clone(), remote_device: theirs.device.clone(), remote_name: theirs.name.clone(), ..Default::default() };
    match role {
        _ if theirs.intent == Intent::Check => {
            let _ = ch.recv().await;
            return Ok(out);
        }
        Some(CodeRole::Invite) => {
            // This device is of the collection; the one that scanned joins.
            {
                let mut c = host.db()?;
                store::add_member(&mut c, &key, &theirs.name, host.now())?;
            }
            ch.send(&Msg::Welcome { collection }).await?;
        }
        Some(CodeRole::Join) => {
            let Msg::Welcome { collection: theirs_c } = ch.recv().await? else {
                return Err(Failure::Broken("expected a welcome".into()));
            };
            host.replace(&theirs_c)?;
            out.joined = true;
        }
        None => {}
    }
    out.sent = serve_pull(host, &mut ch).await?;
    pull(host, &mut ch, &key, &theirs.device, &mut out).await?;
    let _ = ch.recv().await;
    ch.send(&Msg::Bye).await?;
    Ok(out)
}
