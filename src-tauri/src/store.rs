//! Store-managed updates and Windows package storage are separate decisions.
//!
//! It's the same program, but Windows treats an app from the Store differently
//! in two ways that matter here: the Store does the updating, and new files in
//! AppData go to a private folder that's deleted when the app is uninstalled.

use std::path::{Path, PathBuf};

fn managed_updates(windows_package: bool, mac_store: bool) -> bool {
    windows_package || mac_store
}

#[tauri::command]
pub fn is_store_app() -> bool {
    managed_updates(
        windows_package(),
        cfg!(all(target_os = "macos", feature = "mac-app-store")),
    )
}

pub fn windows_package() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
        }
        const APPMODEL_ERROR_NO_PACKAGE: i32 = 15700;
        let mut length = 0;
        // SAFETY: with a length of zero nothing is written to the name, and only
        // the length and the answer come back.
        let answer = unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) };
        answer != APPMODEL_ERROR_NO_PACKAGE
    }
    #[cfg(not(windows))]
    false
}

/// Where the library database, tags and previews are kept.
///
/// The Store version uses a folder of its own outside AppData. Tags have to
/// survive an uninstall, and sharing the other version's folder could be worse:
/// Windows would write to that database but keep its new journal files
/// somewhere the other version can't see.
pub fn data_dir(app_data: PathBuf, home: Option<&Path>, store_app: bool) -> PathBuf {
    match home {
        Some(home) if store_app => home.join(".catwalk"),
        _ => app_data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_store_version_keeps_its_data_outside_app_data() {
        let app_data = PathBuf::from("AppData/wtf.postblink.catwalk");
        let home = Path::new("Users/sam");
        assert_eq!(
            data_dir(app_data.clone(), Some(home), true),
            home.join(".catwalk")
        );
        assert_eq!(data_dir(app_data.clone(), Some(home), false), app_data);
        assert_eq!(data_dir(app_data.clone(), None, true), app_data);
    }

    #[test]
    fn mac_store_updates_never_change_the_catalog_location() {
        let profile = PathBuf::from("container/Application Support/test");
        assert_eq!(
            data_dir(profile.clone(), Some(Path::new("home")), false),
            profile
        );
        assert!(managed_updates(false, true));
        assert!(managed_updates(true, false));
        assert!(!managed_updates(false, false));
    }

    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    #[test]
    fn an_ordinary_program_is_not_a_store_app() {
        assert!(!is_store_app());
    }
}
