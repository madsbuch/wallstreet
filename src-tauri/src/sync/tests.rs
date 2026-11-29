//! Tests of sync's record and merging, on in-memory databases.

use std::collections::BTreeMap;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel::sqlite::SqliteConnection;

use super::store::{self, Change};
use crate::db::{self, Table};
use crate::ledger::Ledger;

fn open() -> SqliteConnection {
    db::open_in_memory().unwrap()
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Text)]
    v: String,
}

/// Every row of every synced table, as JSON, in a fixed order.
fn contents(c: &mut SqliteConnection) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for t in store::synced_tables(c).unwrap() {
        let cols: Vec<String> = t.columns.iter().map(|c| format!("'{c}', \"{c}\"")).collect();
        let pk: Vec<String> = t.pk.iter().map(|c| format!("\"{c}\"")).collect();
        let rows: Vec<Row> = diesel::sql_query(format!("SELECT json_object({}) AS v FROM \"{}\" ORDER BY {}", cols.join(", "), t.name, pk.join(", ")))
            .load(c)
            .unwrap();
        out.insert(t.name, rows.into_iter().map(|r| r.v).collect());
    }
    out
}

fn all_changes(c: &mut SqliteConnection) -> Vec<Change> {
    store::export(c, 0, 1_000_000).unwrap().0
}

fn set_price(c: &mut SqliteConnection, l: &mut Ledger, isin: &str, year: i32, price: Option<i64>) {
    match price {
        Some(p) => {
            l.prices.entry(isin.into()).or_default().insert(year, p);
        }
        None => {
            if let Some(m) = l.prices.get_mut(isin) {
                m.remove(&year);
            }
        }
    }
    db::save(c, l, &[Table::ManualPrices]).unwrap();
}

/// Exchange everything both ways.
fn sync(a: &mut SqliteConnection, b: &mut SqliteConnection) {
    let from_a = all_changes(a);
    let from_b = all_changes(b);
    store::apply(b, &from_a).unwrap();
    store::apply(a, &from_b).unwrap();
}

// Spec: tandem.TRG-1, tandem.TRG-5, SNC-1, SNC-2
#[test]
fn every_synced_table_has_triggers_that_name_every_column() {
    let mut c = open();
    let tables = store::synced_tables(&mut c).unwrap();
    let names: Vec<&str> = tables.iter().map(|t| t.name.as_str()).collect();
    for expected in ["transactions", "imports", "settings", "chats", "chat_items", "analyst_changes", "market_prices", "fx_reference", "fx_fetched", "tandem_members"] {
        assert!(names.contains(&expected), "{expected} syncs");
    }
    for local in store::LOCAL_TABLES {
        assert!(!names.contains(local), "{local} is local to the device");
    }
    #[derive(QueryableByName)]
    struct Trig {
        #[diesel(sql_type = Text)]
        tbl_name: String,
        #[diesel(sql_type = Text)]
        sql: String,
    }
    let triggers: Vec<Trig> = diesel::sql_query("SELECT tbl_name, sql FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'tandem%'")
        .load(&mut c)
        .unwrap();
    for t in &tables {
        let mine: Vec<&Trig> = triggers.iter().filter(|x| x.tbl_name == t.name).collect();
        for kind in ["AFTER INSERT", "AFTER UPDATE", "AFTER DELETE"] {
            let trig = mine.iter().find(|x| x.sql.contains(kind)).unwrap_or_else(|| panic!("{} lacks its {kind} trigger", t.name));
            for col in &t.columns {
                assert!(trig.sql.contains(&format!("\"{col}\"")), "{}'s {kind} trigger misses {col}", t.name);
            }
        }
    }
}

// Spec: tandem.TRG-4
#[test]
fn trigger_sql_uses_nothing_newer_than_sqlite_3_39() {
    let mut c = open();
    // Functions and syntax SQLite added after 3.39 (Android 14's version).
    let newer = ["unixepoch(", "subsec", "->>", "->", "IS DISTINCT", "IS NOT DISTINCT", "octet_length(", "concat(", "concat_ws(", "string_agg(", "timediff(", "jsonb", "unhex(", "json_pretty("];
    for t in store::synced_tables(&mut c).unwrap() {
        for sql in store::trigger_sql(&t) {
            for word in newer {
                assert!(!sql.contains(word), "{}: {word} is newer than SQLite 3.39", t.name);
            }
        }
    }
}

// Spec: SNC-4
#[test]
fn sqlite_is_built_with_extension_loading() {
    let mut c = open();
    #[derive(QueryableByName)]
    struct Opt {
        #[diesel(sql_type = Text)]
        compile_options: String,
    }
    let opts: Vec<Opt> = diesel::sql_query("PRAGMA compile_options").load(&mut c).unwrap();
    assert!(opts.iter().any(|o| o.compile_options == "ENABLE_LOAD_EXTENSION"));
    assert!(!opts.iter().any(|o| o.compile_options == "OMIT_LOAD_EXTENSION"));
}

// Spec: SNC-5, tandem.TRG-2, tandem.TRG-3
#[test]
fn a_migration_that_adds_a_column_gets_triggers_naming_it() {
    let mut c = open();
    c.batch_execute("ALTER TABLE depots ADD COLUMN colour TEXT").unwrap();
    store::after_migration(&mut c).unwrap();
    c.batch_execute("CREATE TABLE depots_new (depot TEXT PRIMARY KEY NOT NULL, kind TEXT, label TEXT, colour TEXT);
                     INSERT INTO depots_new SELECT * FROM depots; DROP TABLE depots; ALTER TABLE depots_new RENAME TO depots;")
        .unwrap();
    store::after_migration(&mut c).unwrap();
    c.batch_execute("INSERT INTO depots (depot, colour) VALUES ('D', 'red')").unwrap();
    let ch = all_changes(&mut c);
    let d = ch.iter().find(|x| x.tbl == "depots").unwrap();
    assert!(d.val.contains("\"colour\":\"red\""));
}

// Spec: tandem.SYN-1, tandem.SYN-2, tandem.SYN-11
#[test]
fn two_devices_merge_their_changes_and_the_later_one_wins() {
    let (mut a, mut b) = (open(), open());
    let (mut la, mut lb) = (Ledger::default(), Ledger::default());
    set_price(&mut a, &mut la, "X", 2022, Some(100));
    set_price(&mut b, &mut lb, "Y", 2022, Some(200));
    sync(&mut a, &mut b);
    let (la2, lb2) = (db::load(&mut a).unwrap(), db::load(&mut b).unwrap());
    assert_eq!(la2.prices, lb2.prices);
    assert_eq!(la2.prices.len(), 2, "both changes kept: merged, not replaced");

    // Both change X; B's change is later.
    let (mut la, mut lb) = (la2, lb2);
    set_price(&mut a, &mut la, "X", 2022, Some(111));
    std::thread::sleep(std::time::Duration::from_millis(5));
    set_price(&mut b, &mut lb, "X", 2022, Some(222));
    sync(&mut a, &mut b);
    assert_eq!(db::load(&mut a).unwrap().prices["X"][&2022], 222);
    assert_eq!(db::load(&mut b).unwrap().prices["X"][&2022], 222);

    // A deletion syncs too.
    let mut la = db::load(&mut a).unwrap();
    set_price(&mut a, &mut la, "Y", 2022, None);
    sync(&mut a, &mut b);
    assert!(!db::load(&mut b).unwrap().prices.get("Y").is_some_and(|m| m.contains_key(&2022)));
    assert_eq!(contents(&mut a), contents(&mut b));
}

// Spec: tandem.SYN-2
#[test]
fn saving_a_table_unchanged_records_no_change() {
    let mut c = open();
    let mut l = Ledger::default();
    set_price(&mut c, &mut l, "X", 2022, Some(1));
    set_price(&mut c, &mut l, "Y", 2022, Some(2));
    let before = store::clock(&mut c).unwrap().seq;
    let snapshot = all_changes(&mut c);
    // A save rewrites the whole table; only the row that differs is a change.
    set_price(&mut c, &mut l, "Y", 2022, Some(3));
    let (changed, ..) = store::export(&mut c, before, 100).unwrap();
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(changed[0].pk, r#"["Y",2022]"#);
    let x_now = all_changes(&mut c).into_iter().find(|x| x.pk.contains("\"X\"")).unwrap();
    let x_then = snapshot.into_iter().find(|x| x.pk.contains("\"X\"")).unwrap();
    assert_eq!(x_now, x_then, "the untouched row keeps its clock");
}

/// A small random walk of changes on several devices, merged in different orders.
// Spec: tandem.SYN-12
#[test]
fn every_device_reaches_the_same_rows_whatever_order_changes_arrive_in() {
    let mut seed: u64 = 0x5eed;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut devices: Vec<(SqliteConnection, Ledger)> = (0..3).map(|_| (open(), Ledger::default())).collect();
    let mut batches: Vec<Vec<Change>> = Vec::new();
    for round in 0..6 {
        for (c, l) in devices.iter_mut() {
            let since = store::clock(c).unwrap().seq;
            for _ in 0..4 {
                let isin = ["A", "B", "C"][next(3) as usize];
                let price = if next(4) == 0 { None } else { Some((next(1000) + 1) as i64) };
                set_price(c, l, isin, 2020 + next(2) as i32, price);
            }
            batches.push(store::export(c, since, 1000).unwrap().0);
        }
        // Some devices hear of some changes as they go.
        if round % 2 == 1 {
            let i = next(3) as usize;
            let b = batches[next(batches.len() as u64) as usize].clone();
            store::apply(&mut devices[i].0, &b).unwrap();
            devices[i].1 = db::load(&mut devices[i].0).unwrap();
        }
    }
    // Each fresh device gets every batch, in its own order.
    let mut results = Vec::new();
    for order in 0..4 {
        let mut c = open();
        let mut idx: Vec<usize> = (0..batches.len()).collect();
        for i in (1..idx.len()).rev() {
            let j = next(i as u64 + 1) as usize;
            idx.swap(i, j);
        }
        if order == 0 {
            idx.reverse();
        }
        for i in idx {
            store::apply(&mut c, &batches[i]).unwrap();
        }
        results.push(contents(&mut c)["manual_prices"].clone());
    }
    for r in &results[1..] {
        assert_eq!(r, &results[0]);
    }
    // And the devices themselves, once everything has gone round.
    for i in 0..3 {
        for j in 0..3 {
            if i != j {
                let ch = all_changes(&mut devices[j].0);
                store::apply(&mut devices[i].0, &ch).unwrap();
            }
        }
    }
    let first = contents(&mut devices[0].0)["manual_prices"].clone();
    assert_eq!(first, results[0]);
    for d in devices.iter_mut().skip(1) {
        assert_eq!(contents(&mut d.0)["manual_prices"], first);
    }
}

// Spec: tandem.SYN-13
#[test]
fn rows_colliding_on_a_unique_column_keep_the_lower_id() {
    let setup = |c: &mut SqliteConnection| {
        c.batch_execute("CREATE TABLE tags (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL UNIQUE)").unwrap();
        store::refresh_triggers(c).unwrap();
    };
    let (mut a, mut b) = (open(), open());
    setup(&mut a);
    setup(&mut b);
    a.batch_execute("INSERT INTO tags VALUES ('b-id', 'lager')").unwrap();
    b.batch_execute("INSERT INTO tags VALUES ('a-id', 'lager')").unwrap();
    sync(&mut a, &mut b);
    // A deleted its own (higher) row; B dropped the arriving one. The deletions travel.
    sync(&mut a, &mut b);
    for c in [&mut a, &mut b] {
        assert_eq!(contents(c)["tags"], vec![r#"{"id":"a-id","name":"lager"}"#.to_string()]);
    }
}

// Spec: SNC-1, tandem.SYN-15
#[test]
fn settings_and_keys_sync_but_sync_bookkeeping_does_not() {
    let mut c = open();
    let mut s = crate::settings::Settings::default();
    s.set_key(crate::settings::Provider::OpenRouter, Some("sk-or-1".into()));
    db::save_settings(&mut c, &s).unwrap();
    store::set_pulled(&mut c, "peer", "dev", 5).unwrap();
    let ch = all_changes(&mut c);
    assert!(ch.iter().any(|x| x.tbl == "settings" && x.val.contains("sk-or-1")));
    for local in store::LOCAL_TABLES {
        assert!(!ch.iter().any(|x| x.tbl == *local), "{local} never syncs");
    }
}

// Spec: tandem.SYN-22
#[test]
fn joining_replaces_the_data_without_sending_its_deletion() {
    let (mut a, mut b) = (open(), open());
    let (mut la, mut lb) = (Ledger::default(), Ledger::default());
    set_price(&mut a, &mut la, "A", 2022, Some(1));
    set_price(&mut b, &mut lb, "B", 2022, Some(2));
    let site = store::clock(&mut b).unwrap().site;
    store::replace_with_collection(&mut b, "collection").unwrap();
    assert!(db::load(&mut b).unwrap().prices.is_empty());
    assert!(all_changes(&mut b).is_empty(), "nothing of what was there is sent");
    assert_ne!(store::clock(&mut b).unwrap().site, site, "a new device id");
    sync(&mut a, &mut b);
    assert_eq!(db::load(&mut b).unwrap().prices, db::load(&mut a).unwrap().prices);
}

// Spec: tandem.SYN-16
#[test]
fn a_database_restored_from_an_older_copy_is_detected() {
    let dir = std::env::temp_dir().join(format!("wallstreet-restore-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(db::FILE_NAME);
    let mut c = db::open(&path).unwrap();
    let mut l = Ledger::default();
    set_price(&mut c, &mut l, "A", 2022, Some(1));
    store::write_marker(&mut c, &path).unwrap();
    assert!(!store::restored_by_marker(&mut c, &path).unwrap());
    let old = store::clock(&mut c).unwrap();
    // Later changes, a newer marker; then the older database comes back.
    let copy = dir.join("copy.sqlite");
    c.batch_execute(&format!("VACUUM INTO '{}'", copy.display())).unwrap();
    set_price(&mut c, &mut l, "B", 2022, Some(2));
    store::write_marker(&mut c, &path).unwrap();
    drop(c);
    std::fs::copy(&copy, &path).unwrap();
    let mut c = db::open(&path).unwrap();
    assert!(store::restored_by_marker(&mut c, &path).unwrap());
    // Restored with its marker: a device that pulled further says so.
    assert!(store::restored_by_peer(&mut c, &old.site, old.seq + 3).unwrap());
    assert!(!store::restored_by_peer(&mut c, &old.site, old.seq).unwrap());
    store::set_pulled(&mut c, "peer", "dev", 9).unwrap();
    store::start_over(&mut c).unwrap();
    assert_ne!(store::clock(&mut c).unwrap().site, old.site);
    assert_eq!(store::pulled(&mut c, "peer", "dev").unwrap(), 0, "syncs from scratch");
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

// Spec: tandem.SYN-8
#[test]
fn a_device_is_of_the_collection_once_added() {
    let mut c = open();
    let d = store::ensure_device(&mut c, || ("s".into(), "p".into()), "Mac", 1).unwrap();
    assert!(store::is_member(&mut c, &d.public_key).unwrap());
    assert!(!store::is_member(&mut c, "other").unwrap());
    store::add_member(&mut c, "other", "Phone", 2).unwrap();
    assert!(store::is_member(&mut c, "other").unwrap());
    assert_eq!(store::ensure_device(&mut c, || unreachable!(), "Mac", 3).unwrap(), d, "made once");
}

// Spec: SNC-3
#[test]
fn integer_keys_become_uuids_in_order_with_their_references() {
    use diesel_migrations::MigrationHarness;
    let mut c = SqliteConnection::establish(":memory:").unwrap();
    // Up to the analyst's migration, then rows with integer ids.
    let all = c.pending_migrations(db::MIGRATIONS).unwrap();
    for m in all.iter().take(2) {
        c.run_migration(m.as_ref()).unwrap();
    }
    c.batch_execute(
        r#"INSERT INTO imports (file_name, imported_at, rows, added, updated) VALUES ('a', 100, 1, 1, 0), ('b', 100, 1, 1, 0), ('c', 50, 1, 1, 0);
           INSERT INTO chats VALUES ('x', NULL, 1, 1);
           INSERT INTO chat_items (chat_id, body, created_at) VALUES ('x', '{"kind":"user","text":"hi"}', 5), ('x', '{"kind":"change","id":1,"summary":"s","path":null,"state":"done"}', 5);
           INSERT INTO analyst_changes (chat_id, item_id, action, before, after, state, created_at) VALUES ('x', 2, '{}', '1', NULL, 'done', 5);"#,
    )
    .unwrap();
    db::migrate(&mut c).unwrap();
    let l = db::load(&mut c).unwrap();
    let names: Vec<&str> = l.imports.iter().map(|i| i.file_name.as_str()).collect();
    assert_eq!(names, ["c", "a", "b"], "in time order, ties in the old order");
    assert!(l.imports.iter().all(|i| uuid::Uuid::parse_str(&i.id).is_ok_and(|u| u.get_version_num() == 7)));
    let chat = crate::chats::load(&mut c, "x").unwrap();
    let crate::chats::ChatItem::Change { id, .. } = &chat.items[1] else { panic!("{:?}", chat.items) };
    let rec = crate::chats::change(&mut c, id).unwrap();
    let item = crate::chats::item(&mut c, rec.item_id.as_deref().unwrap()).unwrap();
    assert!(matches!(item, Some(crate::chats::ChatItem::Change { .. })), "the change and its item still point at each other");
}

// ---------------------------------------------------------------------------
// Conversations between devices, over an in-memory pipe
// ---------------------------------------------------------------------------

use std::sync::{Mutex, MutexGuard};

use super::session::{self, CodeRole, Failure, Host};
use super::wire::{self, Intent, Refusal};

struct TestHost {
    db: Mutex<SqliteConnection>,
    name: String,
    codes: Mutex<BTreeMap<String, CodeRole>>,
}

impl TestHost {
    fn new(name: &str) -> TestHost {
        let mut c = open();
        store::ensure_device(&mut c, wire::generate_keys, name, 1).unwrap();
        TestHost { db: Mutex::new(c), name: name.into(), codes: Mutex::new(BTreeMap::new()) }
    }
    fn key(&self) -> String {
        store::device(&mut self.db.lock().unwrap()).unwrap().unwrap().public_key
    }
    fn tag(&self) -> String {
        session::collection_tag(&store::device(&mut self.db.lock().unwrap()).unwrap().unwrap().collection)
    }
    fn price(&self, isin: &str, p: i64) {
        let mut c = self.db.lock().unwrap();
        let mut l = db::load(&mut c).unwrap();
        set_price(&mut c, &mut l, isin, 2024, Some(p));
    }
    fn prices(&self) -> BTreeMap<String, BTreeMap<i32, i64>> {
        db::load(&mut self.db.lock().unwrap()).unwrap().prices
    }
}

impl Host for TestHost {
    fn db(&self) -> Result<MutexGuard<'_, SqliteConnection>, String> {
        self.db.lock().map_err(|e| e.to_string())
    }
    fn apply(&self, changes: &[Change]) -> Result<usize, String> {
        store::apply(&mut *self.db()?, changes)
    }
    fn replace(&self, collection: &str) -> Result<(), String> {
        store::replace_with_collection(&mut *self.db()?, collection)
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn take_code(&self, token: &str) -> Option<CodeRole> {
        self.codes.lock().unwrap().remove(token)
    }
    fn now(&self) -> i64 {
        100
    }
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

fn talk(a: &TestHost, b: &TestHost, intent: Intent, expect: Option<&str>, role: Option<CodeRole>) -> (Result<session::Outcome, Failure>, Result<session::Outcome, Failure>) {
    block(async {
        let (x, y) = tokio::io::duplex(1 << 20);
        tokio::join!(session::initiate(a, x, intent, expect, role), session::respond(b, y))
    })
}

// Spec: tandem.SYN-9, tandem.SYN-21, tandem.SYN-22, tandem.SYN-1
#[test]
fn a_device_joins_by_a_code_either_shows_and_then_they_sync() {
    let mac = TestHost::new("Mac");
    mac.price("A", 1);
    let phone = TestHost::new("Phone");
    phone.price("PHONE-ONLY", 9);
    // The Mac shows a code; the phone scans it and joins.
    mac.codes.lock().unwrap().insert("t1".into(), CodeRole::Invite);
    let (p, m) = talk(&phone, &mac, Intent::Pair { token: "t1".into() }, Some(&mac.key()), Some(CodeRole::Invite));
    assert!(p.as_ref().unwrap().joined, "{p:?} {m:?}");
    assert!(m.is_ok());
    assert_eq!(phone.prices(), mac.prices(), "the collection replaced what the phone had");
    assert_eq!(phone.tag(), mac.tag());
    // The code worked once.
    let (p, _) = talk(&phone, &mac, Intent::Pair { token: "t1".into() }, Some(&mac.key()), Some(CodeRole::Invite));
    assert_eq!(p.unwrap_err(), Failure::Refused(Refusal::BadCode));

    // From now on they sync both ways.
    phone.price("B", 2);
    mac.price("C", 3);
    let (p, m) = talk(&phone, &mac, Intent::Sync { collection: phone.tag() }, None, None);
    assert!(p.is_ok() && m.is_ok(), "{p:?} {m:?}");
    assert_eq!(phone.prices(), mac.prices());
    assert_eq!(mac.prices().len(), 3);

    // A third device shows a code to join; the phone scans it.
    let pad = TestHost::new("Pad");
    pad.codes.lock().unwrap().insert("t2".into(), CodeRole::Join);
    let (p, d) = talk(&phone, &pad, Intent::Pair { token: "t2".into() }, Some(&pad.key()), Some(CodeRole::Join));
    assert!(p.is_ok() && d.as_ref().unwrap().joined, "{p:?} {d:?}");
    assert_eq!(pad.prices(), phone.prices());
    // The Mac hears of the pad through the phone, and lets it in.
    let _ = talk(&phone, &mac, Intent::Sync { collection: phone.tag() }, None, None);
    let (d, m) = talk(&pad, &mac, Intent::Sync { collection: pad.tag() }, None, None);
    assert!(d.is_ok() && m.is_ok(), "{d:?} {m:?}");
}

// Spec: tandem.SYN-8
#[test]
fn a_device_not_of_the_collection_is_turned_away() {
    let mac = TestHost::new("Mac");
    let stranger = TestHost::new("Stranger");
    let (s, m) = talk(&stranger, &mac, Intent::Sync { collection: mac.tag() }, None, None);
    assert_eq!(s.unwrap_err(), Failure::Refused(Refusal::NotMember));
    assert_eq!(m.unwrap_err(), Failure::NotMember);
    // A code scanned from someone else is refused for the key it names.
    let (s, _) = talk(&stranger, &mac, Intent::Pair { token: "x".into() }, Some("not-the-mac"), Some(CodeRole::Invite));
    assert_eq!(s.unwrap_err(), Failure::WrongDevice);
}

// Spec: tandem.SYN-16, tandem.SYN-28
#[test]
fn a_device_restored_from_an_older_copy_learns_it_from_the_other() {
    let mac = TestHost::new("Mac");
    let phone = TestHost::new("Phone");
    mac.codes.lock().unwrap().insert("t".into(), CodeRole::Invite);
    talk(&phone, &mac, Intent::Pair { token: "t".into() }, Some(&mac.key()), Some(CodeRole::Invite)).0.unwrap();
    phone.price("A", 1);
    // Keep a copy of the phone's database, then change more and sync.
    let copy = std::env::temp_dir().join(format!("wallstreet-phone-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&copy);
    phone.db.lock().unwrap().batch_execute(&format!("VACUUM INTO '{}'", copy.display())).unwrap();
    phone.price("B", 2);
    talk(&phone, &mac, Intent::Sync { collection: phone.tag() }, None, None).0.unwrap();
    assert!(store::peer(&mut mac.db.lock().unwrap(), &phone.key()).unwrap().unwrap().last_reached_us.is_some());
    // The phone comes back from the copy.
    *phone.db.lock().unwrap() = db::open(&copy).unwrap();
    let (p, _) = talk(&phone, &mac, Intent::Sync { collection: phone.tag() }, None, None);
    assert_eq!(p.unwrap_err(), Failure::Restored);
    let (p, m) = talk(&phone, &mac, Intent::Sync { collection: phone.tag() }, None, None);
    assert!(p.is_ok() && m.is_ok(), "{p:?} {m:?}");
    assert_eq!(phone.prices(), mac.prices());
    assert!(phone.prices().contains_key("B"), "what the copy lacked came back from the Mac");
    let _ = std::fs::remove_file(&copy);
}

/// Two running devices on this machine: one shows a code, the other uses it,
/// then they sync in rounds over TCP.
// Spec: tandem.SYN-1, tandem.SYN-5, tandem.SYN-9, tandem.SYN-23, tandem.SYN-28
#[test]
fn two_running_devices_pair_and_sync_over_tcp() {
    use super::runtime::Runtime;
    use std::sync::Arc;

    struct Shared(Arc<TestHost>, Arc<Runtime>);
    impl Host for Shared {
        fn db(&self) -> Result<MutexGuard<'_, SqliteConnection>, String> {
            self.0.db()
        }
        fn apply(&self, changes: &[Change]) -> Result<usize, String> {
            self.0.apply(changes)
        }
        fn replace(&self, collection: &str) -> Result<(), String> {
            self.0.replace(collection)
        }
        fn name(&self) -> String {
            self.0.name()
        }
        fn take_code(&self, token: &str) -> Option<CodeRole> {
            self.1.take_code(token)
        }
        fn now(&self) -> i64 {
            100
        }
    }
    let dir = std::env::temp_dir().join(format!("wallstreet-rt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::diagnostics::init(&dir);
    let start = |name: &str| {
        let h = Arc::new(TestHost::new(name));
        let rt = Arc::new(Runtime::default());
        rt.start(Arc::new(Shared(h.clone(), rt.clone())), dir.clone());
        (h, rt)
    };
    let (mac, mac_rt) = start("Mac");
    let (phone, phone_rt) = start("Phone");
    mac.price("A", 1);
    tauri::async_runtime::block_on(async {
        // Wait until both listen.
        for _ in 0..100 {
            if mac_rt.status().is_ok_and(|s| s.port.is_some()) && phone_rt.status().is_ok_and(|s| s.port.is_some()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let shown = mac_rt.show_code(CodeRole::Invite).unwrap();
        assert!(shown.svg.contains("<svg"));
        // The code holds the Mac's addresses; on loopback, say where it is.
        let mut code = super::pairing::decode(&shown.text, 0).unwrap();
        code.a = vec![format!("127.0.0.1:{}", mac_rt.status().unwrap().port.unwrap())];
        let text = super::pairing::encode(&code);
        mac_rt.cancel_code();
        assert!(phone_rt.use_code(&text).await.is_err(), "a cancelled code no longer works");
        let shown = mac_rt.show_code(CodeRole::Invite).unwrap();
        let mut code = super::pairing::decode(&shown.text, 0).unwrap();
        code.a = vec![format!("127.0.0.1:{}", mac_rt.status().unwrap().port.unwrap())];
        let text = super::pairing::encode(&code);
        assert!(!phone_rt.read_code(&text).unwrap().replaces_data, "the phone has nothing to lose");
        let used = phone_rt.use_code(&text).await.unwrap();
        assert!(used.joined && used.name == "Mac");
        assert_eq!(phone.prices(), mac.prices());
        // Spec: DGN-5
        let log = crate::diagnostics::entries();
        assert!(
            log.iter().any(|e| e.kind == "sync" && e.message.starts_with("Joined Mac") && e.message.contains("manual_prices 1")),
            "the log says what arrived, by table: {log:?}"
        );

        // Later changes on either side arrive in a round.
        mac.price("B", 2);
        let results = phone_rt.round().await;
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        assert!(phone.prices().contains_key("B"));
        let status = mac_rt.status().unwrap();
        assert_eq!(status.devices.len(), 2);
        let phone_seen = status.devices.iter().find(|d| !d.this_device).unwrap();
        assert!(phone_seen.last_reached_us.is_some(), "the Mac saw the phone reach it");
        assert!(phone_seen.last_synced.is_some(), "and synced with it");
        let mac_seen = phone_rt.status().unwrap().devices.into_iter().find(|d| !d.this_device).unwrap();
        assert!(mac_seen.last_synced.is_some(), "the phone says when it last synced with the Mac");
        let check = phone_rt.check().await.unwrap();
        assert!(check.devices.iter().any(|d| d.name == "Mac" && d.reached), "{check:?}");
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A database file from before sync, with data in every kind of table, opens
/// with sync's migrations and starts sync, as the app does at start.
// Spec: SNC-3, SNC-5, ENG-11
#[test]
fn a_database_from_before_sync_opens_and_starts_sync() {
    use diesel_migrations::MigrationHarness;
    let dir = std::env::temp_dir().join(format!("wallstreet-upgrade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(db::FILE_NAME);
    {
        let mut c = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        c.batch_execute("PRAGMA journal_mode = WAL;").unwrap();
        for m in c.pending_migrations(db::MIGRATIONS).unwrap().iter().take(2) {
            c.run_migration(m.as_ref()).unwrap();
        }
        c.batch_execute(
            r#"INSERT INTO meta VALUES ('ledger.version', '3'), ('market.updated_at', '1700000000');
               INSERT INTO transactions VALUES ('D:1', '1', 'D', '2024-01-02', '2024-01-03', 'buy', 'KØBT', 'Fund æøå', 'IE00B4L5Y983', '', 1500000, 1500000, 1500000, NULL, '9', -100000, 'DKK', 2900, 0, 'tekst');
               INSERT INTO imports (file_name, imported_at, rows, added, updated) VALUES ('a.csv', 1700000000, 1, 1, 0);
               INSERT INTO market_prices VALUES ('IE00B4L5Y983', 2024, 135056, 181.04, 'EUR', 7.4601, '2024-12-30', 'SXRT.DE');
               INSERT INTO settings VALUES ('reader.openrouter_api_key', 'sk-or-1'), ('reader.provider', 'openRouter');
               INSERT INTO chats VALUES ('c1', 'Lager', 1, 2);
               INSERT INTO chat_messages (chat_id, body, model, created_at) VALUES ('c1', '{"role":"user","content":"hej"}', NULL, 1);
               INSERT INTO chat_items (chat_id, body, created_at) VALUES ('c1', '{"kind":"proposal","id":1,"summary":"s","lost":"l","state":"proposed"}', 1);
               INSERT INTO analyst_changes (chat_id, item_id, action, before, after, state, created_at) VALUES ('c1', 1, '{"action":"setPrice"}', 'null', NULL, 'proposed', 1);"#,
        )
        .unwrap();
    }
    let mut c = db::open(&path).unwrap();
    assert_eq!(store::problem(), None, "sync's record was made");
    assert!(!store::restored_by_marker(&mut c, &path).unwrap());
    store::ensure_device(&mut c, super::wire::generate_keys, "Phone", 1).unwrap();
    store::write_marker(&mut c, &path).unwrap();
    let l = db::load(&mut c).unwrap();
    assert_eq!(l.transactions.len(), 1);
    assert_eq!(l.imports.len(), 1);
    assert_eq!(db::load_settings(&mut c).unwrap().openrouter_api_key.as_deref(), Some("sk-or-1"));
    let chat = crate::chats::load(&mut c, "c1").unwrap();
    let crate::chats::ChatItem::Proposal { id, .. } = &chat.items[0] else { panic!("{:?}", chat.items) };
    assert_eq!(crate::chats::change(&mut c, id).unwrap().state, "proposed");
    let ch = all_changes(&mut c);
    for t in ["transactions", "imports", "market_prices", "settings", "chats", "chat_messages", "chat_items", "analyst_changes", "meta", "tandem_members"] {
        assert!(ch.iter().any(|x| x.tbl == t), "{t} is recorded for sync");
    }
    // And again, as on the next start.
    drop(c);
    let mut c = db::open(&path).unwrap();
    assert!(!store::restored_by_marker(&mut c, &path).unwrap());
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A device whose rows were recorded all at once (as on its first start with
/// sync, when every existing row gets the same change number) sends all of them,
/// however many batches that takes.
// Spec: tandem.SYN-1, tandem.SYN-2
#[test]
fn rows_recorded_together_all_arrive() {
    let mac = TestHost::new("Mac");
    {
        let mut c = mac.db.lock().unwrap();
        // Rows written before sync existed: the triggers are quiet, then sync
        // records them all at once.
        c.batch_execute("UPDATE tandem_clock SET applying = 1").unwrap();
        for i in 0..1234 {
            c.batch_execute(&format!(
                "INSERT INTO transactions VALUES ('D:{i}', '{i}', 'D', '2024-01-02', '2024-01-03', 'buy', 'KØBT', 'F', 'IE00B4L5Y983', '', 1, 1, NULL, NULL, '', -1, 'DKK', 0, 0, '')"
            ))
            .unwrap();
            c.batch_execute(&format!("INSERT INTO fx_reference VALUES ('EUR', '2020-{i:05}', {i})")).unwrap();
        }
        c.batch_execute("UPDATE tandem_clock SET applying = 0").unwrap();
        store::reconcile(&mut c).unwrap();
        // As the first release with sync recorded them: all under one number.
        c.batch_execute("UPDATE tandem_rows SET seq = (SELECT seq FROM tandem_clock)").unwrap();
    }
    let phone = TestHost::new("Phone");
    mac.codes.lock().unwrap().insert("t".into(), CodeRole::Invite);
    let (p, m) = talk(&phone, &mac, Intent::Pair { token: "t".into() }, Some(&mac.key()), Some(CodeRole::Invite));
    assert!(p.is_ok() && m.is_ok(), "{p:?} {m:?}");
    let l = db::load(&mut phone.db.lock().unwrap()).unwrap();
    assert_eq!(l.transactions.len(), 1234, "every transaction arrived");
    assert_eq!(l.fx_reference["EUR"].len(), 1234);
}
