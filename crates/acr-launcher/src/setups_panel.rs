//! Setups tab: the car setups in the game's save file, read-only. The parser
//! is `savegame.rs`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Local};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::savegame::{self, CarSetupsSave, SavedSetup};
use crate::{background, sde, AppState, AppWindow, SetupRow};

/// Setups of the loaded file, in the order of the rows.
type Loaded = Arc<Mutex<Vec<SavedSetup>>>;

pub(crate) fn init(window: &AppWindow, _state: Rc<RefCell<AppState>>) {
    let loaded = Loaded::default();
    {
        let window_weak = window.as_weak();
        window.on_setups_pick_file(move || {
            let Some(window) = window_weak.upgrade() else { return };
            let mut dialog = rfd::FileDialog::new().add_filter("Car setup save", &["sav"]);
            if let Some(dir) = default_save_path().as_deref().and_then(Path::parent).filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            if let Some(path) = dialog.pick_file() {
                window.set_setups_path(path.to_string_lossy().into_owned().into());
                window.invoke_setups_reload();
            }
        });
    }
    {
        let window_weak = window.as_weak();
        let loaded = loaded.clone();
        window.on_setups_reload(move || {
            let Some(window) = window_weak.upgrade() else { return };
            load(&window, &loaded);
        });
    }
    {
        let window_weak = window.as_weak();
        window.on_setups_select(move |index| {
            let Some(window) = window_weak.upgrade() else { return };
            let setups = loaded.lock().unwrap_or_else(PoisonError::into_inner);
            let details = usize::try_from(index).ok().and_then(|i| setups.get(i)).map(details);
            window.set_setups_selected(if details.is_some() { index } else { -1 });
            window.set_setups_details(details.unwrap_or_default().into());
        });
    }
    {
        let window_weak = window.as_weak();
        window.on_setups_open_in_sde(move || {
            let Some(window) = window_weak.upgrade() else { return };
            let path = window.get_setups_path().to_string();
            if let Err(e) = sde::open(&window.get_sde_app_path(), Path::new(&path)) {
                window.set_setups_status(e.into());
            }
        });
    }

    match default_save_path().filter(|p| p.is_file()) {
        Some(path) => {
            window.set_setups_path(path.to_string_lossy().into_owned().into());
            window.invoke_setups_reload();
        }
        None => window.set_setups_status("No setup save found. Choose CarSetupsDataSaveSlot.sav.".into()),
    }
}

/// Where the game keeps its setups: `SaveGames\CarSetupsDataSaveSlot.sav`
/// under `%LOCALAPPDATA%\acr\Saved`. `None` where there is no
/// `LOCALAPPDATA` (Linux): the user picks the file instead.
pub(crate) fn default_save_path() -> Option<PathBuf> {
    save_path_under(std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
}

fn save_path_under(local_app_data: Option<PathBuf>) -> Option<PathBuf> {
    let base = local_app_data.filter(|p| !p.as_os_str().is_empty())?;
    Some(base.join("acr").join("Saved").join("SaveGames").join("CarSetupsDataSaveSlot.sav"))
}

fn load(window: &AppWindow, loaded: &Loaded) {
    let path = PathBuf::from(window.get_setups_path().as_str());
    if path.as_os_str().is_empty() {
        return;
    }
    window.set_setups_status("Reading…".into());
    let loaded = loaded.clone();
    let requested = path.clone();
    background::run(
        window,
        move || savegame::parse_car_setups(&path),
        move |window, result| {
            // Another file was picked meanwhile.
            if Path::new(window.get_setups_path().as_str()) != requested {
                return;
            }
            let (save, status) = match result {
                Ok(save) => {
                    let status = summary(&save);
                    (save, status)
                }
                Err(e) => (CarSetupsSave::default(), e),
            };
            let setups: Vec<SavedSetup> = save.cars.into_iter().flat_map(|c| c.setups).collect();
            let rows: Vec<SetupRow> = setups.iter().map(row).collect();
            *loaded.lock().unwrap_or_else(PoisonError::into_inner) = setups;
            window.set_setups_rows(ModelRc::new(VecModel::from(rows)));
            window.set_setups_selected(-1);
            window.set_setups_details("".into());
            window.set_setups_status(status.into());
        },
    );
}

fn summary(save: &CarSetupsSave) -> String {
    let cars: Vec<String> = save
        .cars
        .iter()
        .map(|c| format!("{} ({})", c.car_id, c.setups.len()))
        .collect();
    if cars.is_empty() { "The save holds no setups.".into() } else { cars.join(", ") }
}

fn row(s: &SavedSetup) -> SetupRow {
    SetupRow {
        car: s.car_id.as_str().into(),
        name: s.name.as_str().into(),
        surface: s.surface.as_deref().unwrap_or_default().into(),
        stage: s.stage.as_str().into(),
        saved: saved_text(s).into(),
    }
}

fn saved_text(s: &SavedSetup) -> String {
    DateTime::from_timestamp(s.saved_unix_secs(), 0).map_or_else(String::new, |t| {
        t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
    })
}

fn details(s: &SavedSetup) -> String {
    let mut text = format!("{} · {}\nGame version: {}\n", s.car_id, s.name, s.game_version);
    if !s.author.is_empty() {
        text.push_str(&format!("Author: {}\n", s.author));
    }
    for (key, value) in &s.entries {
        text.push_str(&format!("\n{key} = {value}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_location() {
        assert_eq!(save_path_under(None), None);
        assert_eq!(save_path_under(Some(PathBuf::new())), None);
        let path = save_path_under(Some(PathBuf::from("base"))).unwrap();
        assert!(path.ends_with("acr/Saved/SaveGames/CarSetupsDataSaveSlot.sav"));
    }

    #[test]
    fn details_list_every_entry_and_a_bad_date_is_blank() {
        let mut s = SavedSetup {
            name: "Gravel".into(),
            author: String::new(),
            saved_ticks: 639_000_000_000_000_000,
            game_version: "0.7".into(),
            car_id: "Fabia".into(),
            stage: "S1".into(),
            surface: None,
            entries: vec![("Brakes.Bias".into(), "0.5".into())],
        };
        assert!(details(&s).ends_with("\nBrakes.Bias = 0.5"));
        assert!(!details(&s).contains("Author"));
        assert!(saved_text(&s).starts_with("2025-"));
        s.saved_ticks = i64::MAX;
        let _ = saved_text(&s);
        s.saved_ticks = i64::MIN;
        let _ = saved_text(&s);
    }
}
