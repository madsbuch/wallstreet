//! Copies of the database to go back to, kept by a desktop device while the app
//! runs: one a day for `tandem.snapshot-daily`, then one a week back to
//! `tandem.snapshot-weekly`. And the copy saved before a device joins a
//! collection, which is kept.

use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::sqlite::SqliteConnection;

/// Spec value `tandem.snapshot-daily` (14d).
pub const DAILY_DAYS: i64 = 14;
/// Spec value `tandem.snapshot-weekly` (91d).
pub const WEEKLY_DAYS: i64 = 91;

const PREFIX: &str = "wallstreet-";
const SUFFIX: &str = ".sqlite";

/// Days since 1970-01-01 of a civil date "YYYY-MM-DD".
pub fn day_number(date: &str) -> Option<i64> {
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Which snapshots (by day number) to delete, given those there are and today:
/// all of the last `DAILY_DAYS` stay, then the oldest of each week until
/// `WEEKLY_DAYS`; older ones go.
// Spec: tandem.SYN-18
pub fn to_delete(days: &[i64], today: i64) -> Vec<i64> {
    let mut sorted = days.to_vec();
    sorted.sort();
    let mut kept_weeks = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for d in sorted {
        let age = today - d;
        if age <= DAILY_DAYS {
            continue;
        }
        // Weeks run Monday to Sunday; 1970-01-01 was a Thursday.
        if age > WEEKLY_DAYS || !kept_weeks.insert((d + 3).div_euclid(7)) {
            out.push(d);
        }
    }
    out
}

fn dir(data: &Path) -> PathBuf {
    data.join("snapshots")
}

fn vacuum_into(c: &mut SqliteConnection, to: &Path) -> Result<(), String> {
    let tmp = to.with_extension("partial");
    let _ = std::fs::remove_file(&tmp);
    let path = tmp.to_str().ok_or("The snapshot path isn't valid UTF-8")?.replace('\'', "''");
    c.batch_execute(&format!("VACUUM INTO '{path}'")).map_err(|e| format!("Snapshot: {e}"))?;
    std::fs::rename(&tmp, to).map_err(|e| format!("Snapshot: {e}"))
}

/// Take today's snapshot if there isn't one, and let old ones go.
// Spec: tandem.SYN-18
pub fn keep(c: &mut SqliteConnection, data: &Path, now_unix: i64) -> Result<(), String> {
    let dir = dir(data);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Snapshot: {e}"))?;
    let today_s = crate::yahoo::civil_date(now_unix, 0);
    let today = day_number(&today_s).ok_or("Snapshot: today has no date")?;
    let mut days = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(|e| format!("Snapshot: {e}"))?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(d) = name.strip_prefix(PREFIX).and_then(|n| n.strip_suffix(SUFFIX)).and_then(day_number) {
            days.push(d);
        }
    }
    if !days.contains(&today) {
        vacuum_into(c, &dir.join(format!("{PREFIX}{today_s}{SUFFIX}")))?;
        days.push(today);
    }
    for d in to_delete(&days, today) {
        let date = crate::yahoo::civil_date(d * 86_400, 0);
        let _ = std::fs::remove_file(dir.join(format!("{PREFIX}{date}{SUFFIX}")));
    }
    Ok(())
}

/// Save a complete copy of the database before a device joins a collection.
// Spec: tandem.SYN-22
pub fn before_join(c: &mut SqliteConnection, data: &Path, now_unix: i64) -> Result<PathBuf, String> {
    let dir = dir(data);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Snapshot: {e}"))?;
    let to = dir.join(format!("before-joining-{}-{now_unix}{SUFFIX}", crate::yahoo::civil_date(now_unix, 0)));
    vacuum_into(c, &to)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_count_days() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2026-11-28"), Some(20_785));
        assert_eq!(crate::yahoo::civil_date(20_785 * 86_400, 0), "2026-11-28");
        assert_eq!(day_number("2026-13-01"), None);
    }

    // Spec: tandem.SYN-18
    #[test]
    fn a_daily_copy_for_two_weeks_then_one_a_week_back_to_91_days() {
        let today = 20_785;
        let all: Vec<i64> = (0..=120).map(|age| today - age).collect();
        let gone = to_delete(&all, today);
        let kept: Vec<i64> = all.iter().copied().filter(|d| !gone.contains(d)).collect();
        assert!((0..=DAILY_DAYS).all(|age| kept.contains(&(today - age))), "every day of the last two weeks");
        assert!(kept.iter().all(|d| today - d <= WEEKLY_DAYS), "nothing older than 91 days");
        let older: Vec<i64> = kept.iter().copied().filter(|d| today - d > DAILY_DAYS).collect();
        let weeks: std::collections::BTreeSet<i64> = older.iter().map(|d| (d + 3).div_euclid(7)).collect();
        assert_eq!(weeks.len(), older.len(), "one a week");
        assert!(older.len() >= 10);
        // Kept as days pass: tomorrow deletes only what has aged out.
        let gone2 = to_delete(&kept, today + 1);
        assert!(gone2.len() <= 2, "{gone2:?}");
    }

    #[test]
    fn a_snapshot_is_taken_once_a_day() {
        let dir = std::env::temp_dir().join(format!("wallstreet-snap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = crate::db::open(&dir.join("x.sqlite")).unwrap();
        keep(&mut c, &dir, 20_785 * 86_400).unwrap();
        keep(&mut c, &dir, 20_785 * 86_400 + 60).unwrap();
        let n = std::fs::read_dir(dir.join("snapshots")).unwrap().count();
        assert_eq!(n, 1);
        assert!(before_join(&mut c, &dir, 20_785 * 86_400).unwrap().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
