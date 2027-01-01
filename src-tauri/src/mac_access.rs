//! App-scoped bookmarks stay in the Mac container, never in an exported library.
use crate::error::{AppError, AppResult};
use sha2::{Digest, Sha256};
use std::ffi::{c_char, CString};

extern "C" {
    fn cw_remember(key: *const c_char, path: *const c_char) -> i32;
    fn cw_resume(key: *const c_char, path: *const c_char) -> i32;
    fn cw_forget(key: *const c_char);
    fn cw_close_all();
}

// Neither a path nor an ID from a restored catalog can name an arbitrary file.
fn key(id: &str, root: &str) -> CString {
    let hash = Sha256::new()
        .chain_update(id.len().to_le_bytes())
        .chain_update(id)
        .chain_update(root)
        .finalize();
    CString::new(format!("{hash:x}")).expect("hex has no NUL")
}

pub async fn remember(id: &str, root: &str) -> AppResult<()> {
    let name = key(id, root);
    let path =
        CString::new(root).map_err(|_| AppError::InvalidInput("Invalid library path".into()))?;
    crate::disk::in_background(move || {
        // SAFETY: both C strings live through the synchronous call; Foundation copies them.
        if unsafe { cw_remember(name.as_ptr(), path.as_ptr()) } == 1 {
            Ok(())
        } else {
            Err(AppError::InvalidInput(
                "Couldn’t save access to this folder. Choose it again in the folder picker.".into(),
            ))
        }
    })
    .await
}

pub fn resume(id: &str, root: &str) -> bool {
    let Ok(path) = CString::new(root) else {
        return false;
    };
    // SAFETY: the native bridge retains NSURL objects, not the borrowed pointers.
    unsafe { cw_resume(key(id, root).as_ptr(), path.as_ptr()) == 1 }
}

pub fn forget(id: &str, root: &str) {
    // SAFETY: the key is borrowed only for the duration of this call.
    unsafe { cw_forget(key(id, root).as_ptr()) }
}
pub fn close_all() {
    // SAFETY: the registry synchronizes shutdown with in-flight resolutions.
    unsafe { cw_close_all() }
}
