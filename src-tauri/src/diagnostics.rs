//! Diagnostics: a log of what went wrong and what sync did, which the investor
//! reads under Settings → Diagnostics and can copy to pass on. It is a file
//! beside the database (one JSON object per line), so anything can write to it
//! without the database, and it outlives a crash. Only the newest entries are
//! kept. On Android, what the app prints goes nowhere; this is where it goes.
//!
//! Adapted from madsbuch/learn-polish.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// The log file, set once the app knows its data folder.
static PATH: OnceLock<PathBuf> = OnceLock::new();
/// One writer at a time.
static WRITING: Mutex<()> = Mutex::new(());
/// When the app started.
static STARTED: OnceLock<std::time::Instant> = OnceLock::new();

/// Entries kept (spec value `diagnostics.keep`).
// Spec: DGN-1
pub const KEEP: usize = 300;
/// The longest message kept.
const MESSAGE_MAX: usize = 2400;

pub const FILE_NAME: &str = "diagnostics.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Unix seconds.
    pub at: i64,
    /// What it is about: "start", "panic", "command", "screen", "sync", "database".
    pub kind: String,
    pub message: String,
}

/// Marks the app's start; the first thing it does.
pub fn started() {
    let _ = STARTED.set(std::time::Instant::now());
}

/// Milliseconds since the app started.
pub fn since_start() -> u128 {
    STARTED.get().map_or(0, |t| t.elapsed().as_millis())
}

/// Where the log lives: beside the database, in `dir`. Called once.
// Spec: DGN-3
pub fn init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = PATH.set(dir.join(FILE_NAME));
}

/// Note something. Never fails: a note that can't be written is printed instead.
pub fn note(kind: &str, message: impl Into<String>) {
    let message: String = hide_keys(&message.into()).chars().take(MESSAGE_MAX).collect();
    let entry = Entry { at: crate::ledger::now_unix() as i64, kind: kind.into(), message };
    eprintln!("{}: {}", entry.kind, entry.message);
    let Some(path) = PATH.get() else { return };
    let _lock = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(line) = serde_json::to_string(&entry) else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
    trim(path);
}

/// Anything shaped like an API key (OpenRouter's `sk-or-…`, Anthropic's
/// `sk-ant-…`) is replaced before it is written: the log never holds a key.
// Spec: DGN-7
pub fn hide_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("sk-") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let len = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(tail.len());
        if len >= 12 {
            out.push_str("sk-[hidden]");
        } else {
            out.push_str(&tail[..len]);
        }
        rest = &tail[len..];
    }
    out.push_str(rest);
    out
}

/// Keep the file to the newest entries, once it has grown well past them.
// Spec: DGN-1
fn trim(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    if let Some(kept) = trimmed(&text) {
        let _ = std::fs::write(path, kept);
    }
}

/// The newest `KEEP` lines of `text`, once it holds well over that many.
fn trimmed(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= KEEP * 2 {
        return None;
    }
    Some(lines[lines.len() - KEEP..].join("\n") + "\n")
}

/// The entries, newest first.
// Spec: DGN-1
pub fn entries() -> Vec<Entry> {
    let Some(path) = PATH.get() else { return Vec::new() };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut list: Vec<Entry> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    list.reverse();
    list.truncate(KEEP);
    list
}

pub fn clear() {
    if let Some(path) = PATH.get() {
        let _lock = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(path);
    }
}

/// Every panic goes in the log, with where it happened, then on to the default
/// handler.
// Spec: DGN-4
pub fn note_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".into());
        let thread = std::thread::current().name().map(|n| format!(" (thread {n})")).unwrap_or_default();
        note("panic", format!("{message}{place}{thread}"));
        default(info);
    }));
}

/// Remembers the last message noted under a key, so a failure that repeats
/// (a device that stays unreachable, round after round) is noted once.
static LAST: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Note `message` unless it is what was noted last under `key`.
// Spec: DGN-5
pub fn note_once(kind: &str, key: &str, message: impl Into<String>) {
    let message = message.into();
    if let Ok(mut last) = LAST.lock() {
        if let Some(entry) = last.iter_mut().find(|(k, _)| k == key) {
            if entry.1 == message {
                return;
            }
            entry.1 = message.clone();
        } else {
            last.push((key.to_string(), message.clone()));
        }
    }
    note(kind, message);
}

/// Forget what was noted under `key`, so the next failure there is noted again.
pub fn reset_once(key: &str) {
    if let Ok(mut last) = LAST.lock() {
        last.retain(|(k, _)| k != key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: DGN-7
    #[test]
    fn keys_never_reach_the_log() {
        let text = hide_keys("401 for key sk-or-v1-0123456789abcdef and sk-ant-api03-XYZxyz_123456789; risk-free");
        assert!(!text.contains("0123456789abcdef") && !text.contains("XYZxyz"));
        assert!(text.contains("sk-[hidden] and sk-[hidden];"));
        assert!(text.ends_with("risk-free"), "short words keep their sk-");
    }

    // Spec: DGN-1, DGN-3, DGN-5
    #[test]
    fn notes_are_kept_newest_first_and_trimmed() {
        // Other tests may note things meanwhile: look for this test's own.
        let dir = std::env::temp_dir().join(format!("wallstreet-diagnostics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        init(&dir);
        note("start", "diagnostics-test first");
        note("sync", "diagnostics-test second");
        let list = entries();
        let first = list.iter().position(|e| e.message == "diagnostics-test first").unwrap();
        let second = list.iter().position(|e| e.message == "diagnostics-test second").unwrap();
        assert!(second < first, "newest first");
        assert!(dir.join(FILE_NAME).exists(), "a file beside the database");
        note_once("sync", "diagnostics-test-key", "diagnostics-test same");
        note_once("sync", "diagnostics-test-key", "diagnostics-test same");
        assert_eq!(entries().iter().filter(|e| e.message == "diagnostics-test same").count(), 1, "a repeat is noted once");
        reset_once("diagnostics-test-key");
        note_once("sync", "diagnostics-test-key", "diagnostics-test same");
        assert_eq!(entries().iter().filter(|e| e.message == "diagnostics-test same").count(), 2);
        // Trimming keeps the newest, once the file has grown well past them.
        let text: String = (0..(KEEP * 2 + 5)).map(|n| format!("line {n}\n")).collect();
        let kept = trimmed(&text).unwrap();
        assert_eq!(kept.lines().count(), KEEP);
        assert!(kept.ends_with(&format!("line {}\n", KEEP * 2 + 4)));
        assert!(!kept.contains("line 0\n"), "the oldest went");
        assert_eq!(trimmed("a\nb\n"), None);
    }
}
