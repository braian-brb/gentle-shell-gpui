//! Moving a file or folder to the system's trash, so it can be restored.

use std::path::Path;

/// Into the platform trash (the macOS Trash, the freedesktop trash, the
/// Recycle Bin). Blocking: call off the UI thread.
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    #[allow(unused_mut)]
    let mut context = ::trash::TrashContext::new();
    // NSFileManager needs no Finder automation permission (and plays no sound).
    #[cfg(target_os = "macos")]
    ::trash::macos::TrashContextExtMacos::set_delete_method(
        &mut context,
        ::trash::macos::DeleteMethod::NsFileManager,
    );
    context.delete(path).map_err(|e| e.to_string())
}
