//! Sync's record of the rows (Tandem): triggers on every synced table record each
//! change with a hybrid logical clock, and changes from another device are merged
//! row by row, the later clock winning. Everything here is SQL on the app's own
//! connection; nothing here touches the network.

use std::collections::BTreeMap;
use std::path::Path;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel::sql_types::{BigInt, Integer, Text};
use diesel::sqlite::SqliteConnection;
use serde::{Deserialize, Serialize};

type DbResult<T> = Result<T, String>;

/// Why sync couldn't start on this device, if it couldn't. The app runs on
/// without it, and Settings → Sync says why.
static PROBLEM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn note_problem(e: impl std::fmt::Display) {
    if let Ok(mut p) = PROBLEM.lock() {
        p.get_or_insert_with(|| e.to_string());
    }
}

pub fn problem() -> Option<String> {
    PROBLEM.lock().ok().and_then(|p| p.clone())
}

fn err(e: impl std::fmt::Display) -> String {
    format!("Sync: {e}")
}

/// Tables that belong to this device and never sync: sync's own bookkeeping and
/// Diesel's record of the migrations run here. Every other table syncs.
// Spec: tandem.SYN-10, tandem.SYN-15, SNC-1
pub const LOCAL_TABLES: &[&str] = &["tandem_clock", "tandem_rows", "tandem_device", "tandem_peers", "__diesel_schema_migrations"];

/// The clock's next value: the later of one tick after the last and now
/// (milliseconds since 1970, shifted to leave 16 bits for a counter). Plain SQL that
/// runs on SQLite 3.39.
// Spec: tandem.SYN-11, tandem.TRG-4
const TICK: &str = "UPDATE tandem_clock SET hlc = max(hlc + 1, CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER) * 65536), seq = seq + 1";

/// A synced table: its columns and, in order, the columns of its primary key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub pk: Vec<String>,
}

/// One row's state, as it travels between devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub tbl: String,
    /// The primary key, as a JSON array.
    pub pk: String,
    pub hlc: i64,
    /// The device that made the change.
    pub site: String,
    pub deleted: bool,
    /// The row's values, as a JSON object.
    pub val: String,
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[derive(QueryableByName)]
struct NameRow {
    #[diesel(sql_type = Text)]
    name: String,
}

#[derive(QueryableByName)]
struct ColumnRow {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Integer)]
    pk: i32,
}

fn has_sync_tables(c: &mut SqliteConnection) -> DbResult<bool> {
    let rows: Vec<NameRow> = diesel::sql_query("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'tandem_rows'")
        .load(c)
        .map_err(err)?;
    Ok(!rows.is_empty())
}

/// Every table that syncs, with its columns.
// Spec: tandem.SYN-10
pub fn synced_tables(c: &mut SqliteConnection) -> DbResult<Vec<TableInfo>> {
    let names: Vec<NameRow> =
        diesel::sql_query("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name")
            .load(c)
            .map_err(err)?;
    let mut out = Vec::new();
    for NameRow { name } in names {
        if LOCAL_TABLES.contains(&name.as_str()) {
            continue;
        }
        let cols: Vec<ColumnRow> = diesel::sql_query("SELECT name, type AS kind, pk FROM pragma_table_info(?1) ORDER BY cid")
            .bind::<Text, _>(&name)
            .load(c)
            .map_err(err)?;
        if let Some(b) = cols.iter().find(|c| c.kind.eq_ignore_ascii_case("BLOB")) {
            return Err(err(format!("{name}.{} is a BLOB, which sync can't carry as JSON", b.name)));
        }
        let mut pk: Vec<(i32, String)> = cols.iter().filter(|c| c.pk > 0).map(|c| (c.pk, c.name.clone())).collect();
        pk.sort();
        if pk.is_empty() {
            return Err(err(format!("{name} has no primary key, so its rows can't be told apart between devices")));
        }
        out.push(TableInfo { name, columns: cols.into_iter().map(|c| c.name).collect(), pk: pk.into_iter().map(|(_, n)| n).collect() });
    }
    Ok(out)
}

impl TableInfo {
    /// The primary key as a JSON array, of `prefix` (`NEW.`, `OLD.` or nothing).
    fn pk_json(&self, prefix: &str) -> String {
        let parts: Vec<String> = self.pk.iter().map(|c| format!("{prefix}{}", ident(c))).collect();
        format!("json_array({})", parts.join(", "))
    }

    /// The row's values as a JSON object.
    fn val_json(&self, prefix: &str) -> String {
        let parts: Vec<String> = self.columns.iter().map(|c| format!("{}, {prefix}{}", literal(c), ident(c))).collect();
        format!("json_object({})", parts.join(", "))
    }

    fn path(col: &str) -> String {
        literal(&format!("$.\"{}\"", col.replace('"', "\\\"")))
    }
}

/// The three triggers that record a synced table's changes. Each names every
/// column of the table. Plain SQL that runs on SQLite 3.39.
// Spec: tandem.TRG-1, tandem.TRG-4
pub fn trigger_sql(t: &TableInfo) -> [String; 3] {
    let tbl = literal(&t.name);
    let on = ident(&t.name);
    let quiet = "(SELECT applying FROM tandem_clock) = 0";
    // A row deleted and written back unchanged before the deletion was sent keeps
    // the state it had: a save that rewrites a table changes only what differs.
    let same = "tandem_rows.deleted = 1 AND tandem_rows.prev_hlc IS NOT NULL AND tandem_rows.val = excluded.val";
    let insert = format!(
        "CREATE TRIGGER {name} AFTER INSERT ON {on} WHEN {quiet} BEGIN\n  {TICK};\n  \
         INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)\n  \
         SELECT {tbl}, {pk}, hlc, site, seq, 0, {val} FROM tandem_clock WHERE true\n  \
         ON CONFLICT (tbl, pk) DO UPDATE SET\n    \
         hlc = CASE WHEN {same} THEN tandem_rows.prev_hlc ELSE excluded.hlc END,\n    \
         site = CASE WHEN {same} THEN tandem_rows.prev_site ELSE excluded.site END,\n    \
         seq = CASE WHEN {same} THEN tandem_rows.prev_seq ELSE excluded.seq END,\n    \
         deleted = 0, val = excluded.val, prev_hlc = NULL, prev_site = NULL, prev_seq = NULL;\nEND",
        name = ident(&format!("tandem_ins_{}", t.name)),
        pk = t.pk_json("NEW."),
        val = t.val_json("NEW."),
    );
    let delete = format!(
        "CREATE TRIGGER {name} AFTER DELETE ON {on} WHEN {quiet} BEGIN\n  {TICK};\n  \
         INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)\n  \
         SELECT {tbl}, {pk}, hlc, site, seq, 1, {val} FROM tandem_clock WHERE true\n  \
         ON CONFLICT (tbl, pk) DO UPDATE SET\n    \
         prev_hlc = CASE WHEN tandem_rows.deleted = 0 THEN tandem_rows.hlc ELSE tandem_rows.prev_hlc END,\n    \
         prev_site = CASE WHEN tandem_rows.deleted = 0 THEN tandem_rows.site ELSE tandem_rows.prev_site END,\n    \
         prev_seq = CASE WHEN tandem_rows.deleted = 0 THEN tandem_rows.seq ELSE tandem_rows.prev_seq END,\n    \
         hlc = excluded.hlc, site = excluded.site, seq = excluded.seq, deleted = 1, val = excluded.val;\nEND",
        name = ident(&format!("tandem_del_{}", t.name)),
        pk = t.pk_json("OLD."),
        val = t.val_json("OLD."),
    );
    let changed: Vec<String> = t.columns.iter().map(|c| format!("OLD.{0} IS NOT NEW.{0}", ident(c))).collect();
    let update = format!(
        "CREATE TRIGGER {name} AFTER UPDATE ON {on} WHEN {quiet} AND ({changed}) BEGIN\n  {TICK};\n  \
         INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)\n  \
         SELECT {tbl}, {old_pk}, hlc, site, seq, 1, {old_val} FROM tandem_clock WHERE {old_pk} IS NOT {new_pk}\n  \
         ON CONFLICT (tbl, pk) DO UPDATE SET hlc = excluded.hlc, site = excluded.site, seq = excluded.seq, deleted = 1,\n    \
         val = excluded.val, prev_hlc = NULL, prev_site = NULL, prev_seq = NULL;\n  {TICK};\n  \
         INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)\n  \
         SELECT {tbl}, {new_pk}, hlc, site, seq, 0, {new_val} FROM tandem_clock WHERE true\n  \
         ON CONFLICT (tbl, pk) DO UPDATE SET hlc = excluded.hlc, site = excluded.site, seq = excluded.seq, deleted = 0,\n    \
         val = excluded.val, prev_hlc = NULL, prev_site = NULL, prev_seq = NULL;\nEND",
        name = ident(&format!("tandem_upd_{}", t.name)),
        changed = changed.join(" OR "),
        old_pk = t.pk_json("OLD."),
        new_pk = t.pk_json("NEW."),
        old_val = t.val_json("OLD."),
        new_val = t.val_json("NEW."),
    );
    [insert, update, delete]
}

/// Drop sync's triggers and make them again for every synced table, as the
/// tables are now.
// Spec: tandem.TRG-1, tandem.TRG-2, tandem.TRG-3
pub fn refresh_triggers(c: &mut SqliteConnection) -> DbResult<()> {
    let old: Vec<NameRow> =
        diesel::sql_query("SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'tandem\\_%' ESCAPE '\\'")
            .load(c)
            .map_err(err)?;
    for NameRow { name } in old {
        c.batch_execute(&format!("DROP TRIGGER {}", ident(&name))).map_err(err)?;
    }
    for t in synced_tables(c)? {
        for sql in trigger_sql(&t) {
            c.batch_execute(&sql).map_err(|e| err(format!("{}: {e}", t.name)))?;
        }
    }
    Ok(())
}

/// After each migration: the tables may have new columns or have been rebuilt, so
/// their triggers are made again (once sync's own tables exist).
// Spec: SNC-5, tandem.TRG-2, tandem.TRG-3
pub fn after_migration(c: &mut SqliteConnection) -> DbResult<()> {
    if has_sync_tables(c)? { refresh_triggers(c) } else { Ok(()) }
}

/// After the migrations: this device has an id, the triggers are in place, and
/// sync's record of the rows matches the tables.
pub fn after_migrations(c: &mut SqliteConnection) -> DbResult<()> {
    if !has_sync_tables(c)? {
        return Ok(());
    }
    c.transaction::<_, DieselError, _>(|c| {
        let site = clock(c).map_err(|e| DieselError::QueryBuilderError(e.into()))?.site;
        if site.is_empty() {
            diesel::sql_query("UPDATE tandem_clock SET site = ?1").bind::<Text, _>(crate::db::new_id()).execute(c)?;
        }
        Ok(())
    })
    .map_err(err)?;
    refresh_triggers(c)?;
    reconcile(c)
}

/// Bring sync's record in line with the tables: a row written without its
/// triggers (by a migration, or before sync existed) is recorded as changed now,
/// and a recorded row that is gone is recorded as deleted.
pub fn reconcile(c: &mut SqliteConnection) -> DbResult<()> {
    let tables = synced_tables(c)?;
    c.transaction::<_, DieselError, _>(|c| {
        c.batch_execute(&format!("{TICK};"))?;
        for t in &tables {
            let tbl = literal(&t.name);
            // Each row gets a change number of its own, so they go out in batches.
            let sql = format!(
                "INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)
                 SELECT {tbl}, r.pk, k.hlc, k.site, k.seq + ROW_NUMBER() OVER (ORDER BY r.pk), 0, r.val
                 FROM (SELECT {pk} AS pk, {val} AS val FROM {on}) AS r, tandem_clock AS k
                 WHERE NOT EXISTS (SELECT 1 FROM tandem_rows x WHERE x.tbl = {tbl} AND x.pk = r.pk AND x.deleted = 0 AND x.val = r.val)
                 ON CONFLICT (tbl, pk) DO UPDATE SET hlc = excluded.hlc, site = excluded.site, seq = excluded.seq, deleted = 0,
                   val = excluded.val, prev_hlc = NULL, prev_site = NULL, prev_seq = NULL;
                 UPDATE tandem_clock SET seq = max(seq, (SELECT coalesce(max(seq), 0) FROM tandem_rows));
                 UPDATE tandem_rows SET deleted = 1, hlc = (SELECT hlc FROM tandem_clock), site = (SELECT site FROM tandem_clock),
                   seq = (SELECT seq FROM tandem_clock), prev_hlc = NULL, prev_site = NULL, prev_seq = NULL
                 WHERE tbl = {tbl} AND deleted = 0 AND pk NOT IN (SELECT {pk} FROM {on});",
                pk = t.pk_json(""),
                val = t.val_json(""),
                on = ident(&t.name),
            );
            c.batch_execute(&sql)?;
        }
        Ok(())
    })
    .map_err(err)
}

// ---------------------------------------------------------------------------
// The clock and this device
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct Clock {
    #[diesel(sql_type = BigInt)]
    pub hlc: i64,
    #[diesel(sql_type = BigInt)]
    pub seq: i64,
    #[diesel(sql_type = Text)]
    pub site: String,
}

pub fn clock(c: &mut SqliteConnection) -> DbResult<Clock> {
    diesel::sql_query("SELECT hlc, seq, site FROM tandem_clock WHERE id = 1").get_result(c).map_err(err)
}

/// This device: the collection it is in and its key pair.
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct Device {
    #[diesel(sql_type = Text)]
    pub collection: String,
    #[diesel(sql_type = Text)]
    pub secret_key: String,
    #[diesel(sql_type = Text)]
    pub public_key: String,
}

pub fn device(c: &mut SqliteConnection) -> DbResult<Option<Device>> {
    diesel::sql_query("SELECT collection, secret_key, public_key FROM tandem_device WHERE id = 1")
        .get_result(c)
        .optional()
        .map_err(err)
}

/// Give this device its key pair and a collection of its own, the first time.
/// It is a member of its own collection, under `name`.
pub fn ensure_device(c: &mut SqliteConnection, keys: impl FnOnce() -> (String, String), name: &str, now: i64) -> DbResult<Device> {
    if let Some(d) = device(c)? {
        ensure_member(c, &d.public_key, name, now)?;
        return Ok(d);
    }
    let (secret_key, public_key) = keys();
    let d = Device { collection: crate::db::new_id(), secret_key, public_key };
    diesel::sql_query("INSERT INTO tandem_device (id, collection, secret_key, public_key) VALUES (1, ?1, ?2, ?3)")
        .bind::<Text, _>(&d.collection)
        .bind::<Text, _>(&d.secret_key)
        .bind::<Text, _>(&d.public_key)
        .execute(c)
        .map_err(err)?;
    ensure_member(c, &d.public_key, name, now)?;
    Ok(d)
}

fn ensure_member(c: &mut SqliteConnection, key: &str, name: &str, now: i64) -> DbResult<()> {
    diesel::sql_query("INSERT INTO tandem_members (public_key, name, added_at) VALUES (?1, ?2, ?3) ON CONFLICT (public_key) DO NOTHING")
        .bind::<Text, _>(key)
        .bind::<Text, _>(name)
        .bind::<BigInt, _>(now)
        .execute(c)
        .map_err(err)?;
    Ok(())
}

/// A device of the collection.
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    #[diesel(sql_type = Text)]
    pub public_key: String,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = BigInt)]
    pub added_at: i64,
}

pub fn members(c: &mut SqliteConnection) -> DbResult<Vec<Member>> {
    diesel::sql_query("SELECT public_key, name, added_at FROM tandem_members ORDER BY added_at, public_key").load(c).map_err(err)
}

/// Whether `key` belongs to a device of the collection.
// Spec: tandem.SYN-8
pub fn is_member(c: &mut SqliteConnection, key: &str) -> DbResult<bool> {
    Ok(members(c)?.iter().any(|m| m.public_key == key))
}

/// Let a device into the collection (a change like any other: it syncs).
pub fn add_member(c: &mut SqliteConnection, key: &str, name: &str, now: i64) -> DbResult<()> {
    diesel::sql_query(
        "INSERT INTO tandem_members (public_key, name, added_at) VALUES (?1, ?2, ?3) ON CONFLICT (public_key) DO UPDATE SET name = excluded.name",
    )
    .bind::<Text, _>(key)
    .bind::<Text, _>(name)
    .bind::<BigInt, _>(now)
    .execute(c)
    .map_err(err)?;
    Ok(())
}

pub fn rename_member(c: &mut SqliteConnection, key: &str, name: &str) -> DbResult<()> {
    diesel::sql_query("UPDATE tandem_members SET name = ?2 WHERE public_key = ?1")
        .bind::<Text, _>(key)
        .bind::<Text, _>(name)
        .execute(c)
        .map_err(err)?;
    Ok(())
}

/// Take the device out of the collection; it is no longer let in.
pub fn remove_member(c: &mut SqliteConnection, key: &str) -> DbResult<()> {
    diesel::sql_query("DELETE FROM tandem_members WHERE public_key = ?1").bind::<Text, _>(key).execute(c).map_err(err)?;
    diesel::sql_query("DELETE FROM tandem_peers WHERE public_key = ?1").bind::<Text, _>(key).execute(c).map_err(err)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// What this device knows of the others
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct Peer {
    #[diesel(sql_type = Text)]
    pub public_key: String,
    #[diesel(sql_type = Text)]
    pub device_id: String,
    #[diesel(sql_type = BigInt)]
    pub pulled_seq: i64,
    /// JSON array of "ip:port" strings.
    #[diesel(sql_type = Text)]
    pub addresses: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<BigInt>)]
    pub last_synced: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<BigInt>)]
    pub last_reached_us: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    pub last_error: Option<String>,
}

impl Peer {
    pub fn address_list(&self) -> Vec<String> {
        serde_json::from_str(&self.addresses).unwrap_or_default()
    }
}

pub fn peers(c: &mut SqliteConnection) -> DbResult<Vec<Peer>> {
    diesel::sql_query(
        "SELECT public_key, device_id, pulled_seq, addresses, last_synced, last_reached_us, last_error FROM tandem_peers ORDER BY public_key",
    )
    .load(c)
    .map_err(err)
}

pub fn peer(c: &mut SqliteConnection, key: &str) -> DbResult<Option<Peer>> {
    Ok(peers(c)?.into_iter().find(|p| p.public_key == key))
}

/// How far this device has pulled from `key`, as long as it still has the device
/// id it had then: a device that took a new id is pulled from the start.
pub fn pulled(c: &mut SqliteConnection, key: &str, device_id: &str) -> DbResult<i64> {
    Ok(peer(c, key)?.filter(|p| p.device_id == device_id).map(|p| p.pulled_seq).unwrap_or(0))
}

fn upsert_peer(c: &mut SqliteConnection, key: &str, device_id: &str) -> DbResult<()> {
    diesel::sql_query(
        "INSERT INTO tandem_peers (public_key, device_id, pulled_seq, addresses) VALUES (?1, ?2, 0, '[]')
         ON CONFLICT (public_key) DO UPDATE SET device_id = excluded.device_id,
           pulled_seq = CASE WHEN tandem_peers.device_id = excluded.device_id THEN tandem_peers.pulled_seq ELSE 0 END",
    )
    .bind::<Text, _>(key)
    .bind::<Text, _>(device_id)
    .execute(c)
    .map_err(err)?;
    Ok(())
}

pub fn set_pulled(c: &mut SqliteConnection, key: &str, device_id: &str, seq: i64) -> DbResult<()> {
    upsert_peer(c, key, device_id)?;
    diesel::sql_query("UPDATE tandem_peers SET pulled_seq = max(pulled_seq, ?2) WHERE public_key = ?1")
        .bind::<Text, _>(key)
        .bind::<BigInt, _>(seq)
        .execute(c)
        .map_err(err)?;
    Ok(())
}

/// Remember where a device was found (most recent first, a few kept).
pub fn note_addresses(c: &mut SqliteConnection, key: &str, device_id: &str, found: &[String]) -> DbResult<()> {
    upsert_peer(c, key, device_id)?;
    let mut list: Vec<String> = found.to_vec();
    if let Some(p) = peer(c, key)? {
        for a in p.address_list() {
            if !list.contains(&a) {
                list.push(a);
            }
        }
    }
    list.truncate(8);
    diesel::sql_query("UPDATE tandem_peers SET addresses = ?2 WHERE public_key = ?1")
        .bind::<Text, _>(key)
        .bind::<Text, _>(serde_json::to_string(&list).map_err(err)?)
        .execute(c)
        .map_err(err)?;
    Ok(())
}

/// A sync with `key` finished (`error: None`) or failed.
pub fn note_sync(c: &mut SqliteConnection, key: &str, device_id: &str, now: i64, error: Option<&str>) -> DbResult<()> {
    upsert_peer(c, key, device_id)?;
    // Every bound value is used: SQLite refuses a value with no place to go.
    let sql = "UPDATE tandem_peers SET last_synced = CASE WHEN ?3 IS NULL THEN ?2 ELSE last_synced END, last_error = ?3 WHERE public_key = ?1";
    diesel::sql_query(sql)
        .bind::<Text, _>(key)
        .bind::<BigInt, _>(now)
        .bind::<diesel::sql_types::Nullable<Text>, _>(error)
        .execute(c)
        .map_err(err)?;
    Ok(())
}

/// `key` reached this device (it connected here and proved it is of the collection).
// Spec: tandem.SYN-28
pub fn note_reached_us(c: &mut SqliteConnection, key: &str, device_id: &str, now: i64) -> DbResult<()> {
    upsert_peer(c, key, device_id)?;
    diesel::sql_query("UPDATE tandem_peers SET last_reached_us = ?2 WHERE public_key = ?1")
        .bind::<Text, _>(key)
        .bind::<BigInt, _>(now)
        .execute(c)
        .map_err(err)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Sending and merging changes
// ---------------------------------------------------------------------------

#[derive(QueryableByName)]
struct ChangeRow {
    #[diesel(sql_type = Text)]
    tbl: String,
    #[diesel(sql_type = Text)]
    pk: String,
    #[diesel(sql_type = BigInt)]
    hlc: i64,
    #[diesel(sql_type = Text)]
    site: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Integer)]
    deleted: i32,
    #[diesel(sql_type = Text)]
    val: String,
}

/// The rows changed here after change number `since`, up to `limit` of them, with
/// the number of the last one sent and whether more follow.
// Spec: tandem.SYN-2
pub fn export(c: &mut SqliteConnection, since: i64, limit: i64) -> DbResult<(Vec<Change>, i64, bool)> {
    c.transaction::<_, DieselError, _>(|c| {
        let rows: Vec<ChangeRow> = diesel::sql_query(
            "SELECT tbl, pk, hlc, site, seq, deleted, val FROM tandem_rows WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )
        .bind::<BigInt, _>(since)
        .bind::<BigInt, _>(limit + 1)
        .load(c)?;
        let more = rows.len() as i64 > limit;
        let mut rows: Vec<ChangeRow> = rows.into_iter().take(limit as usize).collect();
        // A batch never ends partway through rows that share a change number:
        // the next one starts after that number, so the rest would never be sent.
        if more && let Some(last) = rows.last().map(|r| r.seq) {
            rows.retain(|r| r.seq != last);
            let rest: Vec<ChangeRow> =
                diesel::sql_query("SELECT tbl, pk, hlc, site, seq, deleted, val FROM tandem_rows WHERE seq = ?1 ORDER BY tbl, pk")
                    .bind::<BigInt, _>(last)
                    .load(c)?;
            rows.extend(rest);
        }
        let more = more && {
            let last = rows.last().map(|r| r.seq).unwrap_or(since);
            #[derive(QueryableByName)]
            struct N {
                #[diesel(sql_type = BigInt)]
                n: i64,
            }
            diesel::sql_query("SELECT count(*) AS n FROM tandem_rows WHERE seq > ?1").bind::<BigInt, _>(last).get_result::<N>(c)?.n > 0
        };
        let upto = rows.last().map(|r| r.seq).unwrap_or(since);
        // Once a deletion is sent, writing the row back is a change of its own.
        diesel::sql_query("UPDATE tandem_rows SET prev_hlc = NULL, prev_site = NULL, prev_seq = NULL WHERE seq > ?1 AND seq <= ?2 AND prev_hlc IS NOT NULL")
            .bind::<BigInt, _>(since)
            .bind::<BigInt, _>(upto)
            .execute(c)?;
        let changes = rows
            .into_iter()
            .map(|r| Change { tbl: r.tbl, pk: r.pk, hlc: r.hlc, site: r.site, deleted: r.deleted != 0, val: r.val })
            .collect();
        Ok((changes, upto, more))
    })
    .map_err(err)
}

#[derive(QueryableByName)]
struct StateRow {
    #[diesel(sql_type = BigInt)]
    hlc: i64,
    #[diesel(sql_type = Text)]
    site: String,
}

/// Record a row's state as this device's own change now (used while applying,
/// when the triggers are quiet).
fn record_own(c: &mut SqliteConnection, tbl: &str, pk: &str, deleted: bool, val: &str) -> QueryResult<()> {
    c.batch_execute(&format!("{TICK};"))?;
    diesel::sql_query(
        "INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)
         SELECT ?1, ?2, hlc, site, seq, ?3, ?4 FROM tandem_clock WHERE true
         ON CONFLICT (tbl, pk) DO UPDATE SET hlc = excluded.hlc, site = excluded.site, seq = excluded.seq,
           deleted = excluded.deleted, val = excluded.val, prev_hlc = NULL, prev_site = NULL, prev_seq = NULL",
    )
    .bind::<Text, _>(tbl)
    .bind::<Text, _>(pk)
    .bind::<Integer, _>(i32::from(deleted))
    .bind::<Text, _>(val)
    .execute(c)?;
    Ok(())
}

fn delete_row(c: &mut SqliteConnection, t: &TableInfo, pk: &str) -> QueryResult<usize> {
    let cond: Vec<String> = t.pk.iter().enumerate().map(|(i, col)| format!("{} = json_extract(?1, '$[{i}]')", ident(col))).collect();
    diesel::sql_query(format!("DELETE FROM {} WHERE {}", ident(&t.name), cond.join(" AND "))).bind::<Text, _>(pk).execute(c)
}

fn insert_row(c: &mut SqliteConnection, t: &TableInfo, val: &str) -> QueryResult<usize> {
    let cols: Vec<String> = t.columns.iter().map(|c| ident(c)).collect();
    let vals: Vec<String> = t.columns.iter().map(|col| format!("json_extract(?1, {})", TableInfo::path(col))).collect();
    diesel::sql_query(format!("INSERT INTO {} ({}) VALUES ({})", ident(&t.name), cols.join(", "), vals.join(", ")))
        .bind::<Text, _>(val)
        .execute(c)
}

/// The key of the row already here that `val` collides with on a unique column.
fn colliding(c: &mut SqliteConnection, t: &TableInfo, val: &str) -> QueryResult<Option<String>> {
    #[derive(QueryableByName)]
    struct Idx {
        #[diesel(sql_type = Text)]
        name: String,
    }
    let indexes: Vec<Idx> = diesel::sql_query("SELECT name FROM pragma_index_list(?1) WHERE \"unique\" = 1 AND origin <> 'pk'")
        .bind::<Text, _>(&t.name)
        .load(c)?;
    for Idx { name } in indexes {
        let cols: Vec<Idx> = diesel::sql_query("SELECT name FROM pragma_index_info(?1) ORDER BY seqno").bind::<Text, _>(&name).load(c)?;
        let cond: Vec<String> = cols.iter().map(|col| format!("{} = json_extract(?1, {})", ident(&col.name), TableInfo::path(&col.name))).collect();
        let sql = format!("SELECT {} AS name FROM {} WHERE {} LIMIT 1", t.pk_json(""), ident(&t.name), cond.join(" AND "));
        if let Some(found) = diesel::sql_query(sql).bind::<Text, _>(val).get_result::<Idx>(c).optional()? {
            return Ok(Some(found.name));
        }
    }
    Ok(None)
}

/// Compare two primary keys (JSON arrays) by their values, element by element.
fn lower_key(a: &str, b: &str) -> bool {
    let parse = |s: &str| serde_json::from_str::<Vec<serde_json::Value>>(s).unwrap_or_default();
    let (a, b) = (parse(a), parse(b));
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = match (x, y) {
            (serde_json::Value::Number(x), serde_json::Value::Number(y)) => {
                x.as_f64().unwrap_or(0.0).partial_cmp(&y.as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
            }
            (serde_json::Value::String(x), serde_json::Value::String(y)) => x.cmp(y),
            _ => x.to_string().cmp(&y.to_string()),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord == std::cmp::Ordering::Less;
        }
    }
    a.len() < b.len()
}

/// Merge changes from another device. A change wins over this device's state of
/// the row when its clock is later (the device id breaks a tie), so every device
/// reaches the same rows whatever order the changes arrive in. Returns how many
/// changed something here.
// Spec: tandem.SYN-2, tandem.SYN-11, tandem.SYN-12, tandem.SYN-13
pub fn apply(c: &mut SqliteConnection, changes: &[Change]) -> DbResult<usize> {
    let tables: BTreeMap<String, TableInfo> = synced_tables(c)?.into_iter().map(|t| (t.name.clone(), t)).collect();
    c.transaction::<_, DieselError, _>(|c| {
        c.batch_execute("UPDATE tandem_clock SET applying = 1")?;
        let mut applied = 0;
        for ch in changes {
            let Some(t) = tables.get(&ch.tbl) else {
                return Err(DieselError::QueryBuilderError(format!("no table {} here", ch.tbl).into()));
            };
            diesel::sql_query("UPDATE tandem_clock SET hlc = max(hlc, ?1)").bind::<BigInt, _>(ch.hlc).execute(c)?;
            let here: Option<StateRow> = diesel::sql_query("SELECT hlc, site FROM tandem_rows WHERE tbl = ?1 AND pk = ?2")
                .bind::<Text, _>(&ch.tbl)
                .bind::<Text, _>(&ch.pk)
                .get_result(c)
                .optional()?;
            if let Some(h) = here
                && (h.hlc, h.site.as_str()) >= (ch.hlc, ch.site.as_str())
            {
                continue;
            }
            delete_row(c, t, &ch.pk)?;
            let mut deleted = ch.deleted;
            if !deleted {
                match insert_row(c, t, &ch.val) {
                    Ok(_) => {}
                    Err(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _)) => {
                        // Two rows collide on a unique column: the lower id stays,
                        // and the other is deleted on every device.
                        match colliding(c, t, &ch.val)? {
                            Some(other) if lower_key(&other, &ch.pk) => {
                                deleted = true;
                            }
                            Some(other) => {
                                let other_val = diesel::sql_query(format!(
                                    "SELECT {} AS name FROM {} WHERE {}",
                                    t.val_json(""),
                                    ident(&t.name),
                                    t.pk.iter().enumerate().map(|(i, col)| format!("{} = json_extract(?1, '$[{i}]')", ident(col))).collect::<Vec<_>>().join(" AND ")
                                ))
                                .bind::<Text, _>(&other)
                                .get_result::<NameRow>(c)?
                                .name;
                                delete_row(c, t, &other)?;
                                record_own(c, &t.name, &other, true, &other_val)?;
                                insert_row(c, t, &ch.val)?;
                            }
                            None => return Err(DieselError::QueryBuilderError(format!("{}: a unique column collides", t.name).into())),
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            if deleted && !ch.deleted {
                // The arriving row lost a collision: its deletion is this device's change.
                record_own(c, &ch.tbl, &ch.pk, true, &ch.val)?;
            } else {
                c.batch_execute("UPDATE tandem_clock SET seq = seq + 1")?;
                diesel::sql_query(
                    "INSERT INTO tandem_rows (tbl, pk, hlc, site, seq, deleted, val)
                     SELECT ?1, ?2, ?3, ?4, seq, ?5, ?6 FROM tandem_clock WHERE true
                     ON CONFLICT (tbl, pk) DO UPDATE SET hlc = excluded.hlc, site = excluded.site, seq = excluded.seq,
                       deleted = excluded.deleted, val = excluded.val, prev_hlc = NULL, prev_site = NULL, prev_seq = NULL",
                )
                .bind::<Text, _>(&ch.tbl)
                .bind::<Text, _>(&ch.pk)
                .bind::<BigInt, _>(ch.hlc)
                .bind::<Text, _>(&ch.site)
                .bind::<Integer, _>(i32::from(ch.deleted))
                .bind::<Text, _>(&ch.val)
                .execute(c)?;
            }
            applied += 1;
        }
        c.batch_execute("UPDATE tandem_clock SET applying = 0")?;
        Ok(applied)
    })
    .map_err(err)
}

// ---------------------------------------------------------------------------
// Joining a collection, and a database restored from an older copy
// ---------------------------------------------------------------------------

/// Empty every synced table and sync's record, and make this device part of
/// `collection` under a new id, ready to receive the collection whole. The
/// triggers are quiet, so nothing of what was here is sent anywhere.
// Spec: tandem.SYN-22
pub fn replace_with_collection(c: &mut SqliteConnection, collection: &str) -> DbResult<()> {
    let tables = synced_tables(c)?;
    c.transaction::<_, DieselError, _>(|c| {
        c.batch_execute("UPDATE tandem_clock SET applying = 1")?;
        for t in &tables {
            c.batch_execute(&format!("DELETE FROM {}", ident(&t.name)))?;
        }
        c.batch_execute("DELETE FROM tandem_rows; DELETE FROM tandem_peers;")?;
        diesel::sql_query("UPDATE tandem_device SET collection = ?1").bind::<Text, _>(collection).execute(c)?;
        diesel::sql_query("UPDATE tandem_clock SET site = ?1, applying = 0").bind::<Text, _>(crate::db::new_id()).execute(c)?;
        Ok(())
    })
    .map_err(err)
}

/// This database was restored from an older copy: it takes a new device id, so
/// the others pull all of it again, and pulls all of theirs again.
// Spec: tandem.SYN-16
pub fn start_over(c: &mut SqliteConnection) -> DbResult<()> {
    c.transaction::<_, DieselError, _>(|c| {
        diesel::sql_query("UPDATE tandem_clock SET site = ?1").bind::<Text, _>(crate::db::new_id()).execute(c)?;
        c.batch_execute("UPDATE tandem_peers SET pulled_seq = 0")?;
        Ok(())
    })
    .map_err(err)
}

/// The marker kept beside the database: this device's id and how far its changes
/// had got. A database whose clock is behind its marker was restored from an
/// older copy.
pub fn marker_path(db: &Path) -> std::path::PathBuf {
    let mut name = db.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".sync-marker");
    db.with_file_name(name)
}

pub fn write_marker(c: &mut SqliteConnection, db: &Path) -> DbResult<()> {
    let k = clock(c)?;
    std::fs::write(marker_path(db), format!("{}\n{}\n", k.site, k.seq)).map_err(err)
}

/// Whether the database was restored from an older copy, by its marker. A
/// missing or unreadable marker says nothing.
// Spec: tandem.SYN-16
pub fn restored_by_marker(c: &mut SqliteConnection, db: &Path) -> DbResult<bool> {
    let Ok(text) = std::fs::read_to_string(marker_path(db)) else { return Ok(false) };
    let mut lines = text.lines();
    let (Some(site), Some(seq)) = (lines.next(), lines.next().and_then(|s| s.trim().parse::<i64>().ok())) else {
        return Ok(false);
    };
    let k = clock(c)?;
    Ok(site != k.site || seq > k.seq)
}

/// Whether a device that pulled `seq` of this device's changes, under the id
/// `site`, has seen changes this database no longer has.
// Spec: tandem.SYN-16
pub fn restored_by_peer(c: &mut SqliteConnection, site: &str, seq: i64) -> DbResult<bool> {
    let k = clock(c)?;
    Ok(site == k.site && seq > k.seq)
}
