//! Open files in Shakedown Engineer, the analysis application.

use std::path::{Path, PathBuf};

use crate::{process, AppWindow};

/// Fill the shared path field from `acr_launcher.toml` and wire its buttons.
/// The Recordings and Setups tabs both show it.
pub(crate) fn init(window: &AppWindow) {
    use slint::ComponentHandle;

    window.set_sde_app_path(crate::launcher_config::load().shakedown_engineer.app_path.into());
    {
        let window_weak = window.as_weak();
        window.on_sde_pick_app(move || {
            let Some(window) = window_weak.upgrade() else { return };
            if let Some(path) = rfd::FileDialog::new().pick_file() {
                window.set_sde_app_path(path.to_string_lossy().into_owned().into());
                window.invoke_sde_save_app_path();
            }
        });
    }
    {
        let window_weak = window.as_weak();
        window.on_sde_save_app_path(move || {
            let Some(window) = window_weak.upgrade() else { return };
            let mut cfg = crate::launcher_config::load();
            cfg.shakedown_engineer.app_path = window.get_sde_app_path().trim().to_string();
            crate::launcher_config::save(&cfg);
        });
    }
}

/// Start `sde-app` with `file` as its first argument.
pub(crate) fn open(configured: &str, file: &Path) -> Result<(), String> {
    let app = find_app(configured, process::exe_dir().as_deref())?;
    // The application may run in another directory.
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    process::spawn_detached(&app, &[&file.to_string_lossy()])
        .map_err(|e| format!("Could not start {}: {e}", app.display()))
}

/// The configured program, or `sde-app` next to the launcher.
fn find_app(configured: &str, launcher_dir: Option<&Path>) -> Result<PathBuf, String> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!("Shakedown Engineer not found at {configured}"))
        };
    }
    launcher_dir
        .map(|dir| dir.join(process::platform_binary_name("sde-app.exe")))
        .filter(|p| p.is_file())
        .ok_or_else(|| "Set the path to sde-app (Shakedown Engineer) first.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use acr_recorder::test_dir::TestDir;

    #[test]
    fn uses_the_configured_program_or_the_one_next_to_the_launcher() {
        let dir = TestDir::new("sde");
        assert!(find_app("", Some(dir.path())).unwrap_err().contains("Set the path"));
        assert!(find_app("", None).is_err());

        let sibling = dir.path().join(process::platform_binary_name("sde-app.exe"));
        std::fs::write(&sibling, "").unwrap();
        assert_eq!(find_app(" ", Some(dir.path())).unwrap(), sibling);

        let other = dir.path().join("other");
        assert!(find_app(&other.to_string_lossy(), Some(dir.path())).unwrap_err().contains("not found"));
        std::fs::write(&other, "").unwrap();
        assert_eq!(find_app(&other.to_string_lossy(), Some(dir.path())).unwrap(), other);
    }
}
