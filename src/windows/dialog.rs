//! The system's file dialogs. They are modal to the window that opens them and run on its thread.
use std::path::PathBuf;

use rfd::FileDialog;
use winit::window::Window;

/// Shows the "open file" dialog; `None` when cancelled.
pub(crate) fn pick_file(window: &Window, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
    dialog(window, filters).pick_file()
}

/// Shows the "open file" dialog: Windows has none that chooses a file or a folder.
pub(crate) fn pick_path(window: &Window, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
    pick_file(window, filters)
}

/// Shows the "choose folder" dialog; `None` when cancelled.
pub(crate) fn pick_folder(window: &Window) -> Option<PathBuf> {
    dialog(window, &[]).pick_folder()
}

/// Shows the "save" dialog, pre-filled with `default_name`; `None` when cancelled.
pub(crate) fn pick_save_path(
    window: &Window,
    default_name: &str,
    filters: &[(&str, &[&str])],
) -> Option<PathBuf> {
    dialog(window, filters)
        .set_file_name(default_name)
        .save_file()
}

fn dialog(window: &Window, filters: &[(&str, &[&str])]) -> FileDialog {
    kinds(filters)
        .into_iter()
        .fold(FileDialog::new().set_parent(window), |d, (name, exts)| {
            d.add_filter(name, &exts)
        })
}

/// The filters as the dialog wants them: extensions without a leading dot, and only filters that have some.
/// Without any, it offers all files.
fn kinds<'a>(filters: &[(&'a str, &[&'a str])]) -> Vec<(&'a str, Vec<&'a str>)> {
    filters
        .iter()
        .filter(|(_, exts)| !exts.is_empty())
        .map(|(name, exts)| {
            let exts = exts.iter().map(|e| e.trim_start_matches('.')).collect();
            (*name, exts)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_dot_and_filters_without_extensions_are_dropped() {
        assert_eq!(
            kinds(&[("All", &[]), ("Images", &["png", ".jpg"])]),
            [("Images", vec!["png", "jpg"])]
        );
    }
}
