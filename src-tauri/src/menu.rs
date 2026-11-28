//! The macOS menu bar: the app menu with "Settings…" (⌘,) between About and
//! Services, and the standard Edit and Window menus. "Settings…" asks the
//! interface to open the settings (`open-settings`), the same place the settings
//! entry leads to.

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{App, Emitter};

const SETTINGS: &str = "settings";

// Spec: dial.ENT-5
pub fn install(app: &mut App) -> tauri::Result<()> {
    let handle = app.handle();
    let settings = MenuItem::with_id(handle, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?;
    let app_menu = Submenu::with_items(
        handle,
        "Wallstreet",
        true,
        &[
            &PredefinedMenuItem::about(handle, Some("About Wallstreet"), None)?,
            &PredefinedMenuItem::separator(handle)?,
            &settings,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::services(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::hide(handle, None)?,
            &PredefinedMenuItem::hide_others(handle, None)?,
            &PredefinedMenuItem::show_all(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::quit(handle, None)?,
        ],
    )?;
    let edit = Submenu::with_items(
        handle,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(handle, None)?,
            &PredefinedMenuItem::redo(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::cut(handle, None)?,
            &PredefinedMenuItem::copy(handle, None)?,
            &PredefinedMenuItem::paste(handle, None)?,
            &PredefinedMenuItem::select_all(handle, None)?,
        ],
    )?;
    let window = Submenu::with_items(
        handle,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(handle, None)?,
            &PredefinedMenuItem::maximize(handle, None)?,
            &PredefinedMenuItem::fullscreen(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::close_window(handle, None)?,
        ],
    )?;
    app.set_menu(Menu::with_items(handle, &[&app_menu, &edit, &window])?)?;
    app.on_menu_event(|app, event| {
        if event.id() == SETTINGS {
            let _ = app.emit("open-settings", ());
        }
    });
    Ok(())
}
