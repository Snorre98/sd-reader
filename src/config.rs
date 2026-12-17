use std::path::{Path, PathBuf};

use crate::generated::policies::DestinationRoot;

/// Resolves a logical destination generated from the MDE model.
pub fn resolve_destination(root: DestinationRoot) -> PathBuf {
    match root {
        DestinationRoot::Pictures => pictures_directory(),
    }
}

/// Returns the platform's Pictures directory.
///
/// Uses `dirs::picture_dir()` (XDG Pictures on Linux, `~/Pictures` on macOS)
/// and falls back to `$HOME/Pictures`.
pub fn pictures_directory() -> PathBuf {
    dirs::picture_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Pictures")))
        .unwrap_or_else(|| PathBuf::from("Pictures"))
}

/// Expands a leading `~` in a user-supplied path.
pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

/// Formats a path for display, abbreviating the home directory with `~`.
pub fn display_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        if rest.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_directory_is_absolute_or_relatively_named() {
        let path = pictures_directory();
        assert!(!path.as_os_str().is_empty());
    }

    #[test]
    fn empty_tilde_path_is_expanded_to_home() {
        let expanded = expand_tilde("~");
        assert_eq!(expanded, dirs::home_dir().unwrap_or_else(|| PathBuf::from("~")));
    }

    #[test]
    fn plain_paths_are_unchanged() {
        assert_eq!(expand_tilde("/tmp/photos"), PathBuf::from("/tmp/photos"));
        assert_eq!(expand_tilde("relative/photos"), PathBuf::from("relative/photos"));
    }
}
