//! Sync as the app hosts it: the app's database connection, its ledger and
//! settings in memory (reloaded when changes arrive), and its pairing codes.

use std::path::PathBuf;
use std::sync::MutexGuard;

use diesel::sqlite::SqliteConnection;
use tauri::{AppHandle, Emitter, Manager};

use super::session::{CodeRole, Host};
use super::store::{self, Change};
use crate::AppState;

pub(crate) struct AppHost {
    pub app: AppHandle,
    pub data_dir: PathBuf,
}

impl AppHost {
    fn state(&self) -> tauri::State<'_, AppState> {
        self.app.state::<AppState>()
    }
}

/// Tell the screens that data changed under them.
fn changed(app: &AppHandle) {
    let _ = app.emit("sync-changed", ());
}

impl Host for AppHost {
    fn db(&self) -> Result<MutexGuard<'_, SqliteConnection>, String> {
        self.state().inner().db.lock().map_err(|e| e.to_string())
    }

    /// Merge, then reload the ledger and settings, holding them (in the order
    /// `AppState::update` takes them) so no change is lost in between.
    fn apply(&self, changes: &[Change]) -> Result<usize, String> {
        let state = self.state();
        let state = state.inner();
        let mut ledger = state.ledger.lock().map_err(|e| e.to_string())?;
        let mut settings = state.settings.lock().map_err(|e| e.to_string())?;
        let mut c = state.db.lock().map_err(|e| e.to_string())?;
        let n = store::apply(&mut c, changes)?;
        if n > 0 {
            *ledger = crate::db::load(&mut c)?;
            *settings = crate::db::load_settings(&mut c)?;
            drop((ledger, settings, c));
            changed(&self.app);
        }
        Ok(n)
    }

    /// A complete copy is saved first, then the collection replaces the data.
    // Spec: tandem.SYN-22
    fn replace(&self, collection: &str) -> Result<(), String> {
        let state = self.state();
        let state = state.inner();
        let mut ledger = state.ledger.lock().map_err(|e| e.to_string())?;
        let mut settings = state.settings.lock().map_err(|e| e.to_string())?;
        let mut c = state.db.lock().map_err(|e| e.to_string())?;
        let now = crate::ledger::now_unix() as i64;
        let copy = super::snapshots::before_join(&mut c, &self.data_dir, now)?;
        // Spec: DGN-5
        crate::diagnostics::note(
            "sync",
            format!(
                "Joining another device's collection: this device's {} transactions were saved to {} and then replaced.",
                ledger.transactions.len(),
                copy.display()
            ),
        );
        store::replace_with_collection(&mut c, collection)?;
        store::ensure_device(&mut c, super::wire::generate_keys, &super::device_name(), now)?;
        *ledger = crate::db::load(&mut c)?;
        *settings = crate::db::load_settings(&mut c)?;
        drop((ledger, settings, c));
        changed(&self.app);
        Ok(())
    }

    fn name(&self) -> String {
        super::device_name()
    }

    fn take_code(&self, token: &str) -> Option<CodeRole> {
        self.state().inner().sync.take_code(token)
    }

    fn now(&self) -> i64 {
        crate::ledger::now_unix() as i64
    }
}
