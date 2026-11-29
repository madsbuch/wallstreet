//! Sync while the app is closed (Android): the system wakes a worker now and
//! then, which runs one round of sync against the app's database and stops.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use diesel::sqlite::SqliteConnection;

use super::runtime::Runtime;
use super::session::{CodeRole, Host};
use super::store::{self, Change};

/// The app's database under `dir`: a development build's in its `dev` folder
/// (DEV-1), a release build's not.
pub fn find_database(dir: &Path) -> Option<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() && depth > 0 {
                walk(&p, depth - 1, out);
            } else if p.file_name().is_some_and(|n| n == crate::db::FILE_NAME) {
                out.push(p);
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, 4, &mut found);
    let dev = |p: &PathBuf| p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "dev");
    found.into_iter().find(|p| dev(p) == cfg!(debug_assertions))
}

struct Standalone {
    db: Mutex<SqliteConnection>,
}

impl Host for Standalone {
    fn db(&self) -> Result<MutexGuard<'_, SqliteConnection>, String> {
        self.db.lock().map_err(|e| e.to_string())
    }
    fn apply(&self, changes: &[Change]) -> Result<usize, String> {
        store::apply(&mut *self.db()?, changes)
    }
    /// Joining happens in the app, where the user agrees to it; never here.
    fn replace(&self, _collection: &str) -> Result<(), String> {
        Err("joining happens in the app".into())
    }
    fn name(&self) -> String {
        super::device_name()
    }
    fn take_code(&self, _token: &str) -> Option<CodeRole> {
        None
    }
    fn now(&self) -> i64 {
        crate::ledger::now_unix() as i64
    }
}

/// Set while the app itself runs in this process: it syncs by itself then.
static APP_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn app_started() {
    APP_RUNNING.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// One round of sync with the collection's devices, from the database under
/// `dir`. Returns how many devices it synced with.
// Spec: tandem.SYN-17
pub fn sync_once(dir: &Path) -> Result<usize, String> {
    if APP_RUNNING.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(0);
    }
    let path = find_database(dir).ok_or("no database yet")?;
    // The app's log, beside its database (DGN-3).
    if let Some(folder) = path.parent() {
        crate::diagnostics::init(folder);
    }
    let mut conn = crate::db::open(&path)?;
    if store::device(&mut conn)?.is_none() {
        return Err("sync hasn't been set up on this device yet".into());
    }
    if store::restored_by_marker(&mut conn, &path)? {
        crate::diagnostics::note("sync", "In the background: this database is an older copy of itself (its marker is ahead of it); it syncs from scratch under a new id.");
        store::start_over(&mut conn)?;
    }
    let host: Arc<dyn Host> = Arc::new(Standalone { db: Mutex::new(conn) });
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let synced = rt.block_on(async {
        let runtime = Runtime::default();
        runtime.attach(host.clone());
        // Give the others a moment to answer the search.
        tokio::time::sleep(Duration::from_secs(3)).await;
        runtime.round().await.into_iter().filter(|(_, r)| r.is_ok()).count()
    });
    let mut c = host.db()?;
    store::write_marker(&mut c, &path)?;
    Ok(synced)
}

/// The Android worker's entry point: `SyncNative.syncOnce(dataDir)` in Kotlin
/// (scripts/android-sync.mjs). The one place the app crate allows unsafe code,
/// as keel.TYP-5 does.
// Spec: tandem.SYN-17, keel.TYP-5
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dk_madsbuch_wallstreet_sync_SyncNative_syncOnce(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    data_dir: jni::objects::JString,
) -> jni::sys::jboolean {
    let dir: String = match env.get_string(&data_dir) {
        Ok(s) => s.into(),
        Err(_) => return jni::sys::JNI_FALSE,
    };
    match std::panic::catch_unwind(|| sync_once(Path::new(&dir))) {
        Ok(Ok(_)) => jni::sys::JNI_TRUE,
        Ok(Err(e)) => {
            crate::diagnostics::note_once("sync", "background", format!("A background sync failed: {e}"));
            jni::sys::JNI_FALSE
        }
        Err(_) => jni::sys::JNI_FALSE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: tandem.SYN-17
    #[test]
    fn a_background_round_finds_the_database_and_runs() {
        let dir = std::env::temp_dir().join(format!("wallstreet-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = if cfg!(debug_assertions) { dir.join("files/dev") } else { dir.join("files") };
        std::fs::create_dir_all(&sub).unwrap();
        assert!(sync_once(&dir).is_err(), "nothing to sync before there is a database");
        let mut c = crate::db::open(&sub.join(crate::db::FILE_NAME)).unwrap();
        store::ensure_device(&mut c, super::super::wire::generate_keys, "Phone", 1).unwrap();
        drop(c);
        assert_eq!(find_database(&dir), Some(sub.join(crate::db::FILE_NAME)));
        assert_eq!(sync_once(&dir).unwrap(), 0, "no other device yet");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
