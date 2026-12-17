use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// A mounted source containing a `DCIM` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceCard {
    pub root: PathBuf,
    pub dcim: PathBuf,
    pub name: String,
    pub removable: bool,
}

impl SourceCard {
    pub fn display_name(&self) -> String {
        format!("{} ({})", self.name, self.root.display())
    }
}

#[derive(Debug, Clone, Default)]
pub struct DiscoveryReport {
    pub cards: Vec<SourceCard>,
    pub warnings: Vec<String>,
}

/// A candidate mount root before checking for a DCIM folder.
#[derive(Debug, Clone)]
pub struct CandidateRoot {
    pub path: PathBuf,
    pub removable: bool,
    pub name: Option<String>,
}

/// Discovers mounted cards using cross-platform disk information plus the
/// platform's usual removable-media directories.
pub fn discover_sources() -> DiscoveryReport {
    discover_candidates(collect_candidate_roots())
}

/// Checks a set of candidate roots for DCIM folders. Injectable for tests.
pub fn discover_candidates<I>(candidates: I) -> DiscoveryReport
where
    I: IntoIterator<Item = CandidateRoot>,
{
    let mut warnings = Vec::new();
    let mut by_path: BTreeMap<PathBuf, SourceCard> = BTreeMap::new();

    for candidate in candidates {
        if !is_plausible_mount_root(&candidate.path) {
            continue;
        }

        let key = fs::canonicalize(&candidate.path).unwrap_or_else(|_| candidate.path.clone());
        match find_dcim_dir(&candidate.path) {
            Ok(Some(dcim)) => {
                let name = candidate
                    .name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| root_name(&candidate.path));
                let card = by_path.entry(key).or_insert_with(|| SourceCard {
                    root: candidate.path.clone(),
                    dcim: dcim.clone(),
                    name: name.clone(),
                    removable: candidate.removable,
                });
                card.removable |= candidate.removable;
                // Prefer a human-readable mount/volume label over device paths
                // such as /dev/mmcblk0p1 that sysinfo may report.
                let name_is_better = card.name.is_empty()
                    || (card.name == root_name(&card.root) && !name.starts_with('/'))
                    || (card.name.starts_with('/') && !name.starts_with('/'));
                if !name.is_empty() && name_is_better {
                    card.name = name;
                }
            }
            Ok(None) => {}
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                warnings.push(format!(
                    "Cannot inspect {}: permission denied (grant Files & Folders access on macOS?)",
                    candidate.path.display()
                ));
            }
            Err(_) => {
                // Stale mounts, autofs entries and non-directory placeholders are ignored.
            }
        }
    }

    let mut cards: Vec<SourceCard> = by_path.into_values().collect();
    cards.sort_by(|a, b| {
        b.removable
            .cmp(&a.removable)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.root.cmp(&b.root))
    });

    DiscoveryReport { cards, warnings }
}

/// Builds a source from an explicit `--source` path. Accepts either a card
/// root containing DCIM or the DCIM directory itself.
pub fn source_from_arg(raw: &Path) -> Result<SourceCard, String> {
    let path = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|err| format!("cannot determine current directory: {err}"))?
            .join(raw)
    };

    let metadata = fs::metadata(&path)
        .map_err(|err| format!("cannot access {}: {err}", path.display()))?;
    if !metadata.is_dir() {
        return Err(format!("source is not a directory: {}", path.display()));
    }

    if root_name(&path).eq_ignore_ascii_case("dcim") {
        let root = path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("DCIM directory has no parent: {}", path.display()))?;
        return Ok(SourceCard {
            name: root_name(&root),
            root,
            dcim: path,
            removable: false,
        });
    }

    match find_dcim_dir(&path) {
        Ok(Some(dcim)) => Ok(SourceCard {
            name: root_name(&path),
            root: path,
            dcim,
            removable: false,
        }),
        Ok(None) => Err(format!("no DCIM folder found in {}", path.display())),
        Err(err) => Err(format!("cannot read {}: {err}", path.display())),
    }
}

fn root_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn find_dcim_dir(root: &Path) -> std::io::Result<Option<PathBuf>> {
    for entry in fs::read_dir(root)? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        if name.to_string_lossy().eq_ignore_ascii_case("dcim") {
            let path = entry.path();
            if fs::metadata(&path).map(|meta| meta.is_dir()).unwrap_or(false) {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

fn is_plausible_mount_root(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path == Path::new("/") {
        return false;
    }
    // Never scan system, virtual or boot filesystems.
    for prefix in [
        "/System",
        "/private/var",
        "/private/etc",
        "/proc",
        "/sys",
        "/dev",
        "/boot",
        "/run/systemd",
    ] {
        if path.starts_with(prefix) {
            return false;
        }
    }
    if let Some(home) = dirs::home_dir()
        && (path == home.as_path() || home.starts_with(path))
    {
        return false;
    }
    true
}

fn collect_candidate_roots() -> Vec<CandidateRoot> {
    let mut candidates = Vec::new();

    // Cross-platform mounted disks. Only removable volumes or mounts under
    // the platform's media roots are considered, so system/container mounts
    // are never inspected for a DCIM folder.
    if let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() {
        for disk in &disks {
            let mount_point = disk.mount_point();
            let removable = disk.is_removable();
            if !removable && !is_under_media_roots(mount_point) {
                continue;
            }
            candidates.push(CandidateRoot {
                path: mount_point.to_path_buf(),
                removable,
                name: Some(disk.name().to_string_lossy().into_owned()),
            });
        }
    }

    #[cfg(target_os = "macos")]
    {
        // macOS automounts external volumes under /Volumes.
        push_child_dirs(Path::new("/Volumes"), true, &mut candidates);
    }

    #[cfg(not(target_os = "macos"))]
    {
        // Linux desktop automounters use /run/media/<user> and /media/<user>;
        // /media and /mnt cover older distributions and manual mounts.
        if let Some(user) = std::env::var_os("USER").filter(|u| !u.is_empty()) {
            push_child_dirs(&Path::new("/run/media").join(&user), true, &mut candidates);
            push_child_dirs(&Path::new("/media").join(&user), true, &mut candidates);
        }
        push_child_dirs(Path::new("/media"), true, &mut candidates);
        push_child_dirs(Path::new("/mnt"), true, &mut candidates);
    }

    candidates
}

fn is_under_media_roots(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        path.starts_with("/Volumes")
    }
    #[cfg(not(target_os = "macos"))]
    {
        ["/run/media", "/media", "/mnt"]
            .iter()
            .any(|root| path.starts_with(root))
    }
}

fn push_child_dirs(parent: &Path, removable_hint: bool, out: &mut Vec<CandidateRoot>) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // Skip symlinks (such as /Volumes/Macintosh HD -> /) and plain files.
        if !file_type.is_dir() {
            continue;
        }
        out.push(CandidateRoot {
            path: entry.path(),
            removable: removable_hint,
            name: Some(name_text.into_owned()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dcim(root: &Path, dcim_name: &str) {
        fs::create_dir_all(root.join(dcim_name).join("100MSDCF")).unwrap();
        fs::write(root.join(dcim_name).join("100MSDCF").join("DSC00001.JPG"), b"jpg").unwrap();
    }

    #[test]
    fn finds_only_candidates_with_dcim() {
        let dir = tempfile::tempdir().unwrap();
        let with_dcim = dir.path().join("card_a");
        make_dcim(&with_dcim, "DCIM");
        let lower_dcim = dir.path().join("card_b");
        make_dcim(&lower_dcim, "dcim");
        let without = dir.path().join("card_c");
        fs::create_dir_all(without.join("OTHER")).unwrap();

        let report = discover_candidates([
            CandidateRoot { path: with_dcim.clone(), removable: true, name: Some("Card A".into()) },
            CandidateRoot { path: lower_dcim.clone(), removable: false, name: None },
            CandidateRoot { path: without, removable: true, name: None },
            CandidateRoot { path: dir.path().join("missing"), removable: true, name: None },
        ]);

        assert!(report.warnings.is_empty());
        assert_eq!(report.cards.len(), 2);
        assert_eq!(report.cards[0].name, "Card A");
        assert!(report.cards[0].removable);
        assert_eq!(report.cards[1].root, lower_dcim);
        assert!(report.cards[1].dcim.ends_with("dcim"));
    }

    #[test]
    fn deduplicates_and_merges_removable_hint() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("card");
        make_dcim(&root, "DCIM");

        let report = discover_candidates([
            CandidateRoot { path: root.clone(), removable: false, name: Some("card".into()) },
            CandidateRoot { path: root.clone(), removable: true, name: Some("card".into()) },
        ]);
        assert_eq!(report.cards.len(), 1);
        assert!(report.cards[0].removable);
    }

    #[test]
    fn prefers_mount_label_over_device_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("4A21-0000");
        make_dcim(&root, "DCIM");

        let report = discover_candidates([
            CandidateRoot { path: root.clone(), removable: true, name: Some("/dev/mmcblk0p1".into()) },
            CandidateRoot { path: root.clone(), removable: true, name: Some("4A21-0000".into()) },
        ]);
        assert_eq!(report.cards.len(), 1);
        assert_eq!(report.cards[0].name, "4A21-0000");

        let report = discover_candidates([
            CandidateRoot { path: root.clone(), removable: true, name: Some("4A21-0000".into()) },
            CandidateRoot { path: root.clone(), removable: true, name: Some("/dev/mmcblk0p1".into()) },
        ]);
        assert_eq!(report.cards[0].name, "4A21-0000");
    }

    #[test]
    fn source_argument_accepts_root_or_dcim() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("EOS_DIGITAL");
        make_dcim(&root, "DCIM");

        let from_root = source_from_arg(&root).unwrap();
        assert_eq!(from_root.root, root);
        assert_eq!(from_root.dcim, root.join("DCIM"));
        assert_eq!(from_root.name, "EOS_DIGITAL");

        let from_dcim = source_from_arg(&root.join("DCIM")).unwrap();
        assert_eq!(from_dcim.root, root);
        assert_eq!(from_dcim.dcim, root.join("DCIM"));

        let err = source_from_arg(dir.path()).unwrap_err();
        assert!(err.contains("no DCIM folder"), "{err}");
    }

    #[test]
    fn push_child_dirs_skips_hidden_entries_and_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("visible")).unwrap();
        fs::create_dir_all(dir.path().join(".hidden")).unwrap();
        fs::write(dir.path().join("file.txt"), b"x").unwrap();

        let mut out = Vec::new();
        push_child_dirs(dir.path(), true, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].path.ends_with("visible"));
        assert!(out[0].removable);
    }
}
