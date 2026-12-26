//! Hand a model to a slicer, or show it in its folder.
//!
//! The slicer gets the file itself, never a copy or a conversion. The front end
//! only ever names a slicer by its id: what gets started is always something
//! found here, or an app picked in the system's own file dialog.

use crate::error::{AppError, AppResult};
use crate::{models, AppState};
use serde::Serialize;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use tauri::State;

/// `app_settings` key for the app the user picked by hand.
const CHOSEN_APP: &str = "slicer_app";
const CHOSEN_ID: &str = "chosen";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slicer {
    pub id: String,
    pub name: String,
}

#[tauri::command]
pub async fn list_slicers(state: State<'_, AppState>) -> AppResult<Vec<Slicer>> {
    let pool = state.db.lock().await.pool.clone();
    let mut slicers = run_blocking(|| Ok(platform::find())).await?;
    if let Some(app) = chosen_app(&pool).await? {
        if app.exists() && !slicers.iter().any(|s| Path::new(&s.id) == app) {
            slicers.push(chosen_slicer(&app));
        }
    }
    Ok(tell_apart(slicers))
}

/// Pick an app that wasn't found. `None` means the dialog was cancelled.
#[tauri::command]
pub async fn choose_slicer(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<Option<Slicer>> {
    use tauri_plugin_dialog::DialogExt;
    let pool = state.db.lock().await.pool.clone();
    let picked = run_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Choose an app to open models");
        #[cfg(windows)]
        let dialog = dialog.add_filter("Apps", &["exe"]);
        #[cfg(target_os = "macos")]
        let dialog = dialog
            .set_directory("/Applications")
            .add_filter("Apps", &["app"]);
        Ok(dialog.blocking_pick_file())
    })
    .await?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|_| AppError::InvalidInput("That app can't be used.".into()))?;
    remember_app(&pool, &path).await?;
    Ok(Some(chosen_slicer(&path)))
}

#[tauri::command]
pub async fn open_in_slicer(
    state: State<'_, AppState>,
    model_id: String,
    slicer_id: String,
) -> AppResult<()> {
    let pool = state.db.lock().await.pool.clone();
    let file = file_on_disk(&pool, &model_id).await?;
    let chosen = match slicer_id.as_str() {
        CHOSEN_ID => Some(chosen_app(&pool).await?.ok_or_else(slicer_gone)?),
        _ => None,
    };
    run_blocking(move || match chosen {
        Some(app) => platform::start_app(&app, &file),
        None => platform::start_found(&slicer_id, &file),
    })
    .await
}

#[tauri::command]
pub async fn show_in_folder(state: State<'_, AppState>, model_id: String) -> AppResult<()> {
    let pool = state.db.lock().await.pool.clone();
    let file = file_on_disk(&pool, &model_id).await?;
    run_blocking(move || {
        tauri_plugin_opener::reveal_item_in_dir(&file).map_err(|e| {
            tracing::warn!("couldn't show {} in its folder: {e}", file.display());
            AppError::InvalidInput("Couldn't open the folder.".into())
        })
    })
    .await
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| AppError::Other(e.to_string()))?
}

async fn file_on_disk(pool: &SqlitePool, model_id: &str) -> AppResult<PathBuf> {
    match models::model_file(pool, model_id).await {
        Err(AppError::NotFound) => Err(AppError::InvalidInput(
            "This file can't be found right now. Its drive may be unplugged, or it was moved since the last scan."
                .into(),
        )),
        found => found,
    }
}

fn slicer_gone() -> AppError {
    AppError::InvalidInput("That slicer can't be found any more. Choose another one.".into())
}

fn couldnt_start(app: &Path, error: impl std::fmt::Display) -> AppError {
    tracing::warn!("couldn't start {}: {error}", app.display());
    AppError::InvalidInput(format!("Couldn't start {}.", app_name(app)))
}

/// Start slicers from the home folder. They'd otherwise sit in ours, which can
/// block an update on Windows and keeps an AppImage mounted after we've quit.
#[cfg(not(target_os = "macos"))]
fn from_home(command: &mut std::process::Command) {
    if let Some(home) = dirs::home_dir().filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
}

// ---- The app picked by hand ----

async fn chosen_app(pool: &SqlitePool) -> AppResult<Option<PathBuf>> {
    let path: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(CHOSEN_APP)
        .fetch_optional(pool)
        .await?;
    Ok(path.map(PathBuf::from))
}

async fn remember_app(pool: &SqlitePool, app: &Path) -> AppResult<()> {
    let path = app.to_str().ok_or_else(|| {
        AppError::InvalidInput("That app's path has characters Catwalk can't save.".into())
    })?;
    sqlx::query(
        "INSERT INTO app_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(CHOSEN_APP)
    .bind(path)
    .execute(pool)
    .await?;
    Ok(())
}

fn chosen_slicer(app: &Path) -> Slicer {
    Slicer {
        id: CHOSEN_ID.into(),
        name: app_name(app),
    }
}

fn app_name(app: &Path) -> String {
    app.file_stem()
        .unwrap_or(app.as_os_str())
        .to_string_lossy()
        .into_owned()
}

// ---- Recognising slicers ----

/// Known slicers, in the order they're offered. The first column is the name
/// with everything but letters and digits removed.
const KNOWN: &[(&str, &str)] = &[
    ("bambustudio", "Bambu Studio"),
    ("orcaslicer", "OrcaSlicer"),
    ("prusaslicer", "PrusaSlicer"),
    ("superslicer", "SuperSlicer"),
    ("ultimakercura", "UltiMaker Cura"),
    ("cura", "UltiMaker Cura"),
    ("crealityprint", "Creality Print"),
    ("elegooslicer", "ElegooSlicer"),
    ("anycubicslicer", "Anycubic Slicer"),
    ("snapmakerorca", "Snapmaker Orca"),
    ("lycheeslicer", "Lychee Slicer"),
    ("chitubox", "CHITUBOX"),
];

fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Place in `KNOWN` of the slicer an app's name or id mentions.
#[cfg(any(not(windows), test))]
fn slicer_in(text: &str) -> Option<usize> {
    let name = squash(text);
    // PrusaSlicer installs its G-code viewer as a second app.
    if name.contains("gcodeviewer") {
        return None;
    }
    KNOWN.iter().position(|(key, _)| match *key {
        // Too short to look for inside other words.
        "cura" => text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case("cura")),
        key => name.contains(key),
    })
}

/// Place in `KNOWN` of a Windows program. The whole name has to match, because
/// uninstallers and crash reporters sit right beside the real thing.
#[cfg(any(windows, test))]
fn slicer_exe(path: &Path) -> Option<usize> {
    let exe = path.extension()?.eq_ignore_ascii_case("exe");
    let name = squash(path.file_stem()?.to_str()?);
    KNOWN.iter().position(|(key, _)| exe && *key == name)
}

/// Everything in these folders, and in the folders just inside them, that
/// `matches` places in `KNOWN`. Installers use either `Vendor/App` or `App`.
#[cfg(any(not(target_os = "linux"), test))]
fn look_in(
    folders: &[PathBuf],
    levels: usize,
    matches: &dyn Fn(&Path) -> Option<usize>,
) -> Vec<(usize, PathBuf)> {
    let mut found = Vec::new();
    for entry in folders.iter().filter_map(|f| f.read_dir().ok()).flatten() {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if let Some(place) = matches(&path) {
            found.push((place, path));
        } else if levels > 0 && entry.file_type().is_ok_and(|t| t.is_dir()) {
            found.extend(look_in(&[path], levels - 1, matches));
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Two versions of one slicer need names that can be told apart.
fn tell_apart(mut slicers: Vec<Slicer>) -> Vec<Slicer> {
    let names: Vec<String> = slicers.iter().map(|s| s.name.clone()).collect();
    for slicer in &mut slicers {
        if slicer.id != CHOSEN_ID && names.iter().filter(|n| **n == slicer.name).count() > 1 {
            let id = slicer.id.trim_end_matches(".desktop");
            slicer.name = format!("{} ({id})", slicer.name);
        }
    }
    slicers
}

// ---- Linux ----

/// What to change in the environment of apps started from our AppImage.
///
/// An AppImage points GTK and friends at the libraries packed inside it. Another
/// app that picks those up can crash or look wrong, and they vanish when Catwalk
/// quits. `None` means unset.
#[cfg(any(target_os = "linux", test))]
fn without_appimage(
    vars: impl IntoIterator<Item = (String, String)>,
    appdir: &str,
) -> Vec<(String, Option<String>)> {
    // Set by the AppImage's start script without mentioning its own folder.
    const OURS: &[&str] = &[
        "APPDIR",
        "APPIMAGE",
        "ARGV0",
        "OWD",
        "GDK_BACKEND",
        "GTK_THEME",
    ];
    let mut changes = Vec::new();
    for (name, value) in vars {
        if OURS.contains(&name.as_str()) || name == "GTK_PATH" {
            changes.push((name, None));
        } else if value.contains(appdir) {
            let kept: Vec<&str> = value
                .split(':')
                .filter(|part| !part.is_empty() && !Path::new(part).starts_with(appdir))
                .collect();
            changes.push((name, (!kept.is_empty()).then(|| kept.join(":"))));
        }
    }
    changes
}

/// The command from a menu entry, with the file filled in.
///
/// Entries can ask for a `file://` address instead of a path, and Bambu Studio's
/// Flatpak does, then fails to load the model from it. A plain path works
/// everywhere, so that's what they all get.
#[cfg(any(target_os = "linux", test))]
fn fill_in(command: Vec<String>, file: &Path) -> Vec<std::ffi::OsString> {
    let mut filled = Vec::new();
    let mut given = false;
    for part in command {
        match part.as_str() {
            "%f" | "%F" | "%u" | "%U" => {
                given = true;
                filled.push(file.into());
            }
            // Flatpak: what follows is a list of addresses. Make it a list of paths.
            "@@u" => filled.push("@@".into()),
            // The entry's icon, name and location, which nothing here needs.
            "%i" | "%c" | "%k" => {}
            _ => filled.push(part.replace("%%", "%").into()),
        }
    }
    if !given {
        filled.push(file.into());
    }
    filled
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use gio::prelude::*;

    /// Installed apps, whichever way they were installed: the system's own list
    /// covers packages, Flatpak, Snap and AppImages that were added to the menu.
    fn installed() -> Vec<(usize, String, gio::AppInfo)> {
        let mut apps: Vec<_> = gio::AppInfo::all()
            .into_iter()
            .filter(|app| app.should_show())
            .filter_map(|app| {
                let id = app.id()?.to_string();
                let place = slicer_in(&id).or_else(|| slicer_in(&app.display_name()))?;
                Some((place, id, app))
            })
            .collect();
        apps.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        apps
    }

    pub fn find() -> Vec<Slicer> {
        installed()
            .into_iter()
            .map(|(place, id, _)| Slicer {
                id,
                name: KNOWN[place].1.into(),
            })
            .collect()
    }

    pub fn start_found(id: &str, file: &Path) -> AppResult<()> {
        let (_, _, app) = installed()
            .into_iter()
            .find(|(_, found, _)| found == id)
            .ok_or_else(slicer_gone)?;
        let name = app.display_name();
        let parts = app
            .commandline()
            .and_then(|line| gio::glib::shell_parse_argv(line).ok())
            .map(|parts| parts.iter().map(|p| p.to_string_lossy().into()).collect())
            .ok_or_else(|| couldnt_start(Path::new(name.as_str()), "unreadable command"))?;
        let mut parts = fill_in(parts, file).into_iter();
        let program = parts.next().ok_or_else(slicer_gone)?;
        let mut command = std::process::Command::new(program);
        command.args(parts);
        start(command, Path::new(name.as_str()))
    }

    pub fn start_app(app: &Path, file: &Path) -> AppResult<()> {
        let mut command = std::process::Command::new(app);
        command.arg(file);
        start(command, app)
    }

    fn start(mut command: std::process::Command, app: &Path) -> AppResult<()> {
        use std::os::unix::process::CommandExt;
        from_home(&mut command);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // Closing Catwalk from a terminal shouldn't take the slicer with it.
            .process_group(0);
        for (name, value) in environment_changes() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => slicer_gone(),
            std::io::ErrorKind::PermissionDenied => AppError::InvalidInput(format!(
                "{} isn't allowed to run. Mark it as executable in its file properties, then try again.",
                app_name(app)
            )),
            _ => couldnt_start(app, e),
        })?;
        // A broken install gives up straight away. Handing the file to a copy
        // that's already open ends quickly too, but without an error.
        for _ in 0..15 {
            if let Some(status) = child.try_wait()? {
                return match status.success() {
                    true => Ok(()),
                    false => Err(couldnt_start(app, status)),
                };
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Collect it when it closes, or it stays listed as a dead process.
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    fn environment_changes() -> Vec<(String, Option<String>)> {
        match std::env::var("APPDIR") {
            Ok(appdir) if !appdir.is_empty() => without_appimage(
                std::env::vars_os()
                    .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))),
                &appdir,
            ),
            _ => Vec::new(),
        }
    }
}

// ---- macOS ----

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn find() -> Vec<Slicer> {
        let mut folders = vec![PathBuf::from("/Applications")];
        folders.extend(dirs::home_dir().map(|home| home.join("Applications")));
        look_in(&folders, 1, &|path| {
            let app = path.extension()?.eq_ignore_ascii_case("app");
            slicer_in(path.file_stem()?.to_str()?).filter(|_| app)
        })
        .into_iter()
        .map(|(_, path)| Slicer {
            id: path.to_string_lossy().into_owned(),
            name: app_name(&path),
        })
        .collect()
    }

    pub fn start_found(id: &str, file: &Path) -> AppResult<()> {
        if !find().iter().any(|slicer| slicer.id == id) {
            return Err(slicer_gone());
        }
        start_app(Path::new(id), file)
    }

    pub fn start_app(app: &Path, file: &Path) -> AppResult<()> {
        if !app.exists() {
            return Err(slicer_gone());
        }
        let out = std::process::Command::new("/usr/bin/open")
            .arg("-a")
            .arg(app)
            .arg(file)
            .output()
            .map_err(|e| couldnt_start(app, e))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(couldnt_start(app, String::from_utf8_lossy(&out.stderr)))
        }
    }
}

// ---- Windows ----

#[cfg(windows)]
mod platform {
    use super::*;

    pub fn find() -> Vec<Slicer> {
        let mut folders: Vec<PathBuf> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        // Where installers go when they don't ask for an administrator.
        folders.extend(dirs::data_local_dir().map(|local| local.join("Programs")));
        folders.dedup();
        look_in(&folders, 2, &slicer_exe)
            .into_iter()
            .map(|(place, path)| Slicer {
                id: path.to_string_lossy().into_owned(),
                name: KNOWN[place].1.into(),
            })
            .collect()
    }

    pub fn start_found(id: &str, file: &Path) -> AppResult<()> {
        if !find().iter().any(|slicer| slicer.id == id) {
            return Err(slicer_gone());
        }
        start_app(Path::new(id), file)
    }

    pub fn start_app(app: &Path, file: &Path) -> AppResult<()> {
        let mut command = std::process::Command::new(app);
        from_home(&mut command);
        command
            .arg(file)
            .spawn()
            .map(drop)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => slicer_gone(),
                _ => couldnt_start(app, e),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(place: Option<usize>) -> Option<&'static str> {
        place.map(|p| KNOWN[p].1)
    }

    #[test]
    fn slicers_are_recognised_however_they_were_installed() {
        for (text, expected) in [
            ("com.bambulab.BambuStudio.desktop", Some("Bambu Studio")),
            ("BambuStudio", Some("Bambu Studio")),
            ("com.orcaslicer.OrcaSlicer.desktop", Some("OrcaSlicer")),
            ("appimagekit_9f-OrcaSlicer.desktop", Some("OrcaSlicer")),
            ("com.prusa3d.PrusaSlicer.desktop", Some("PrusaSlicer")),
            ("com.prusa3d.PrusaSlicer.GCodeViewer.desktop", None),
            ("com.ultimaker.cura.desktop", Some("UltiMaker Cura")),
            ("UltiMaker Cura 5.8.1", Some("UltiMaker Cura")),
            ("io.mango3d.LycheeSlicer.desktop", Some("Lychee Slicer")),
            ("Snapmaker_Orca", Some("Snapmaker Orca")),
            ("org.gnome.design.VectorSlicer.desktop", None),
            ("curator.desktop", None),
            ("ai.storyteller.texturecraft.desktop", None),
        ] {
            assert_eq!(known(slicer_in(text)), expected, "{text}");
        }
    }

    #[test]
    fn windows_helpers_are_not_mistaken_for_the_slicer() {
        for (file, expected) in [
            ("bambu-studio.exe", Some("Bambu Studio")),
            ("orca-slicer.exe", Some("OrcaSlicer")),
            ("prusa-slicer.exe", Some("PrusaSlicer")),
            ("UltiMaker-Cura.EXE", Some("UltiMaker Cura")),
            ("prusa-slicer-console.exe", None),
            ("prusa-gcodeviewer.exe", None),
            ("Uninstall OrcaSlicer.exe", None),
            ("orca-slicer.dll", None),
            ("CuraEngine.exe", None),
        ] {
            assert_eq!(known(slicer_exe(Path::new(file))), expected, "{file}");
        }
    }

    #[test]
    fn slicers_are_found_in_either_folder_layout() {
        let root = std::env::temp_dir().join(format!("catwalk-slicers-{}", uuid::Uuid::new_v4()));
        for file in [
            "Prusa3D/PrusaSlicer/prusa-slicer.exe",
            "Prusa3D/PrusaSlicer/prusa-gcodeviewer.exe",
            "Bambu Studio/bambu-studio.exe",
            "UltiMaker Cura 5.8.1/UltiMaker-Cura.exe",
            "Too/Far/Down/orca-slicer.exe",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let folders = [root.clone(), root.join("not there")];
        let found: Vec<_> = look_in(&folders, 2, &slicer_exe)
            .into_iter()
            .map(|(place, _)| KNOWN[place].1)
            .collect();
        assert_eq!(found, ["Bambu Studio", "PrusaSlicer", "UltiMaker Cura"]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn two_versions_of_a_slicer_get_different_names() {
        let slicer = |id: &str, name: &str| Slicer {
            id: id.into(),
            name: name.into(),
        };
        let names: Vec<String> = tell_apart(vec![
            slicer("a.desktop", "OrcaSlicer"),
            slicer("b.desktop", "OrcaSlicer"),
            slicer("c.desktop", "PrusaSlicer"),
        ])
        .into_iter()
        .map(|s| s.name)
        .collect();
        assert_eq!(names, ["OrcaSlicer (a)", "OrcaSlicer (b)", "PrusaSlicer"]);
    }

    #[test]
    fn apps_started_from_the_appimage_do_not_inherit_its_libraries() {
        let app = "/tmp/.mount_CatwalAbc";
        let var = |k: &str, v: &str| (k.to_string(), v.replace("$APPDIR", app));
        let changes = without_appimage(
            [
                var("HOME", "/home/me"),
                var("PATH", "$APPDIR/usr/bin:/usr/local/bin:/usr/bin"),
                var("LD_LIBRARY_PATH", "$APPDIR/usr/lib/:"),
                var(
                    "XDG_DATA_DIRS",
                    "$APPDIR/usr/share:/usr/share:/var/lib/flatpak/exports/share",
                ),
                var("GTK_PATH", "$APPDIR//usr/lib/gtk-3.0:/usr/lib64/gtk-3.0"),
                var("GDK_BACKEND", "x11"),
                var("APPDIR", "$APPDIR"),
                var("OTHER", "/tmp/.mount_CatwalAbcdef/lib"),
            ],
            app,
        );
        let expected = [
            ("PATH", Some("/usr/local/bin:/usr/bin")),
            ("LD_LIBRARY_PATH", None),
            (
                "XDG_DATA_DIRS",
                Some("/usr/share:/var/lib/flatpak/exports/share"),
            ),
            ("GTK_PATH", None),
            ("GDK_BACKEND", None),
            ("APPDIR", None),
            // Another AppImage's folder that only starts the same way.
            ("OTHER", Some("/tmp/.mount_CatwalAbcdef/lib")),
        ];
        let changes: Vec<_> = changes.iter().map(|(k, v)| (&**k, v.as_deref())).collect();
        assert_eq!(changes, expected);
    }

    #[test]
    fn menu_entries_always_get_a_plain_path() {
        let file = Path::new("/m/Lucas's 50% #2.stl");
        for (command, expected) in [
            (
                "/usr/bin/flatpak run --file-forwarding com.bambulab.BambuStudio @@u %U @@",
                "/usr/bin/flatpak run --file-forwarding com.bambulab.BambuStudio @@ FILE @@",
            ),
            (
                "prusa-slicer --single-instance %F",
                "prusa-slicer --single-instance FILE",
            ),
            ("cura %i -name %c %f", "cura -name FILE"),
            ("slicer --fill=20%%", "slicer --fill=20% FILE"),
        ] {
            let parts = command.split(' ').map(String::from).collect();
            let expected: Vec<std::ffi::OsString> = expected
                .split(' ')
                .map(|p| if p == "FILE" { file.into() } else { p.into() })
                .collect();
            assert_eq!(fill_in(parts, file), expected, "{command}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_app_that_gives_up_straight_away_is_reported() {
        let file = Path::new("/nothing.stl");
        assert!(platform::start_app(Path::new("/bin/false"), file).is_err());
        assert!(platform::start_app(Path::new("/bin/true"), file).is_ok());
    }

    #[tokio::test]
    async fn the_chosen_app_is_remembered_and_can_be_replaced() {
        let pool = crate::db::memory_pool().await;
        assert_eq!(chosen_app(&pool).await.unwrap(), None);
        for app in ["/opt/one/Slicer.AppImage", "/opt/two/Other.AppImage"] {
            remember_app(&pool, Path::new(app)).await.unwrap();
            assert_eq!(chosen_app(&pool).await.unwrap(), Some(app.into()));
        }
        assert_eq!(
            chosen_slicer(Path::new("/opt/two/Other.AppImage")).name,
            "Other"
        );
    }

    /// A stand-in slicer has to receive the exact path, odd characters and all.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_chosen_app_is_given_the_file_itself() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("catwalk-open-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let app = dir.join("slicer.sh");
        let file = dir.join("-it's a \"part\" $HOME; é.stl");
        std::fs::write(&file, "x").unwrap();

        let refused = platform::start_app(&app, &file).unwrap_err().to_string();
        assert!(refused.contains("can't be found"), "{refused}");
        std::fs::write(
            &app,
            "#!/bin/sh\nprintf '%s|%s' \"$#\" \"$1\" > \"$0.tmp\" && mv \"$0.tmp\" \"$0.out\"\n",
        )
        .unwrap();
        let refused = platform::start_app(&app, &file).unwrap_err().to_string();
        assert!(refused.contains("executable"), "{refused}");

        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test starting a process can briefly hold the script open.
        while platform::start_app(&app, &file).is_err() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let out = dir.join("slicer.sh.out");
        for _ in 0..250 {
            if out.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let got = std::fs::read_to_string(&out).unwrap();
        assert_eq!(got, format!("1|{}", file.display()));
        std::fs::remove_dir_all(&dir).ok();
    }
}
