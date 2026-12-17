use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::domain::MediaFile;
use crate::generated::policies::{ARCHIVE_DIR_NAME, ConflictPolicy, DeleteMode};
use crate::hash::{files_identical, hash_file};
use crate::layout::{LayoutTemplate, render_for};

/// Inputs that influence transfer planning.
#[derive(Debug, Clone)]
pub struct PlanOptions {
    pub destination_root: PathBuf,
    pub template: LayoutTemplate,
    pub conflict_policy: ConflictPolicy,
    pub delete_mode: DeleteMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// Copy to the computed target without a suffix.
    Copy,
    /// Copy with a numeric suffix because the original target collided.
    CopyRenamed,
    /// A destination file with identical content already exists; skip the copy.
    SkipIdentical,
    /// The conflict policy is "skip existing" and the target name is taken.
    SkipExisting,
    /// The normal target is absent, but an identical file already sits in this
    /// folder's staging archive. The source is never deleted for this action.
    SkipArchived,
}

impl ActionKind {
    pub const fn is_copy(self) -> bool {
        matches!(self, Self::Copy | Self::CopyRenamed)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::CopyRenamed => "Copy (renamed)",
            Self::SkipIdentical => "Skip identical",
            Self::SkipExisting => "Skip existing",
            Self::SkipArchived => "Already archived",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlannedTransfer {
    pub source: PathBuf,
    pub file_name: String,
    /// Target file, or the matching archive file for `SkipArchived`.
    pub destination: PathBuf,
    /// Destination path relative to the destination root.
    pub relative_destination: PathBuf,
    /// Leaf folder that directly holds the photos for this item.
    pub target_dir: PathBuf,
    pub size: u64,
    pub action: ActionKind,
    /// Delete the source file after its copy is verified (or after a verified identical match).
    pub delete_source: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanSummary {
    pub total: usize,
    pub copy_count: usize,
    pub renamed_count: usize,
    pub skip_identical_count: usize,
    pub skip_existing_count: usize,
    pub skip_archived_count: usize,
    pub bytes_to_copy: u64,
    pub delete_count: usize,
}

#[derive(Debug, Clone)]
pub struct TransferPlan {
    pub destination_root: PathBuf,
    pub items: Vec<PlannedTransfer>,
    pub summary: PlanSummary,
}

/// Computes conflict-aware transfer actions for the selected files.
///
/// The planner never writes to disk. Existing targets are inspected, and
/// planned names are reserved in a case-insensitive set so batches cannot
/// collide on case-insensitive filesystems such as APFS.
pub fn build_plan(files: &[MediaFile], options: &PlanOptions) -> TransferPlan {
    let mut ordered: Vec<&MediaFile> = files.iter().collect();
    ordered.sort_by(|a, b| {
        a.relative_source
            .cmp(&b.relative_source)
            .then_with(|| a.source_path.cmp(&b.source_path))
    });

    let mut reserved: HashSet<String> = HashSet::new();
    let mut archive_cache: HashMap<PathBuf, ArchiveFolder> = HashMap::new();
    let mut items = Vec::with_capacity(ordered.len());
    let mut summary = PlanSummary::default();

    for file in ordered {
        let target_dir_rel = render_for(&options.template, &file.camera, file.capture_date);
        let target_dir = options.destination_root.join(&target_dir_rel);
        let base_rel = target_dir_rel.join(&file.file_name);
        let base_dest = options.destination_root.join(&base_rel);
        let base_occupied = path_occupied(&base_dest);
        let base_reserved = reserved.contains(&path_key(&base_rel));

        // The archive is consulted only when the normal target is absent.
        let archived_match = if base_occupied {
            None
        } else {
            find_archived_match(
                &mut archive_cache,
                &target_dir,
                &file.source_path,
                file.size,
            )
        };

        if let Some(archive_match) = archived_match {
            let archive_rel = archive_match
                .strip_prefix(&options.destination_root)
                .map(Path::to_path_buf)
                .unwrap_or_else(|_| {
                    let archive_name = archive_match
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    target_dir_rel.join(ARCHIVE_DIR_NAME).join(archive_name)
                });
            summary.total += 1;
            summary.skip_archived_count += 1;
            items.push(PlannedTransfer {
                source: file.source_path.clone(),
                file_name: file.file_name.clone(),
                destination: archive_match,
                relative_destination: archive_rel,
                target_dir,
                size: file.size,
                action: ActionKind::SkipArchived,
                delete_source: false,
            });
            continue;
        }

        let (relative_destination, action) = match options.conflict_policy {
            ConflictPolicy::SkipIdentical => {
                if base_occupied {
                    if files_identical(&file.source_path, &base_dest).unwrap_or(false) {
                        (base_rel.clone(), ActionKind::SkipIdentical)
                    } else {
                        let rel = next_available(
                            &base_rel,
                            &options.destination_root,
                            &reserved,
                        );
                        (rel, ActionKind::CopyRenamed)
                    }
                } else if base_reserved {
                    let rel = next_available(
                        &base_rel,
                        &options.destination_root,
                        &reserved,
                    );
                    (rel, ActionKind::CopyRenamed)
                } else {
                    (base_rel.clone(), ActionKind::Copy)
                }
            }
            ConflictPolicy::Rename => {
                if base_occupied || base_reserved {
                    let rel = next_available(
                        &base_rel,
                        &options.destination_root,
                        &reserved,
                    );
                    (rel, ActionKind::CopyRenamed)
                } else {
                    (base_rel.clone(), ActionKind::Copy)
                }
            }
            ConflictPolicy::Skip => {
                if base_occupied || base_reserved {
                    (base_rel.clone(), ActionKind::SkipExisting)
                } else {
                    (base_rel.clone(), ActionKind::Copy)
                }
            }
        };

        reserved.insert(path_key(&relative_destination));

        let delete_source = match action {
            ActionKind::Copy | ActionKind::CopyRenamed => {
                options.delete_mode == DeleteMode::DeleteAfterVerify
            }
            ActionKind::SkipIdentical => options.delete_mode == DeleteMode::DeleteAfterVerify,
            ActionKind::SkipExisting | ActionKind::SkipArchived => false,
        };

        summary.total += 1;
        match action {
            ActionKind::Copy => {
                summary.copy_count += 1;
                summary.bytes_to_copy += file.size;
            }
            ActionKind::CopyRenamed => {
                summary.copy_count += 1;
                summary.renamed_count += 1;
                summary.bytes_to_copy += file.size;
            }
            ActionKind::SkipIdentical => summary.skip_identical_count += 1,
            ActionKind::SkipExisting => summary.skip_existing_count += 1,
            ActionKind::SkipArchived => summary.skip_archived_count += 1,
        }
        if delete_source {
            summary.delete_count += 1;
        }

        let destination = options.destination_root.join(&relative_destination);
        items.push(PlannedTransfer {
            source: file.source_path.clone(),
            file_name: file.file_name.clone(),
            destination,
            relative_destination,
            target_dir,
            size: file.size,
            action,
            delete_source,
        });
    }

    TransferPlan {
        destination_root: options.destination_root.clone(),
        items,
        summary,
    }
}

struct ArchiveEntry {
    path: PathBuf,
    size: u64,
    hash: Option<blake3::Hash>,
    hashed: bool,
}

#[derive(Default)]
struct ArchiveFolder {
    loaded: bool,
    entries: Vec<ArchiveEntry>,
}

/// Finds an identical regular, non-hidden file inside a leaf folder's staging
/// archive. The archive directory itself must be a real directory (symlinks
/// are ignored). Matching uses size first, then lazily computed BLAKE3 hashes.
fn find_archived_match(
    cache: &mut HashMap<PathBuf, ArchiveFolder>,
    target_dir: &Path,
    source: &Path,
    size: u64,
) -> Option<PathBuf> {
    let folder = cache.entry(target_dir.to_path_buf()).or_default();
    if !folder.loaded {
        folder.loaded = true;
        let archive_dir = target_dir.join(ARCHIVE_DIR_NAME);
        if let Ok(meta) = fs::symlink_metadata(&archive_dir)
            && meta.file_type().is_dir()
            && let Ok(entries) = fs::read_dir(&archive_dir)
        {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if !file_type.is_file() {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                folder.entries.push(ArchiveEntry {
                    path: entry.path(),
                    size: meta.len(),
                    hash: None,
                    hashed: false,
                });
            }
            folder.entries.sort_by(|a, b| a.path.cmp(&b.path));
        }
    }

    if !folder.entries.iter().any(|entry| entry.size == size) {
        return None;
    }

    let source_hash = hash_file(source).ok()?;
    for entry in &mut folder.entries {
        if entry.size != size {
            continue;
        }
        if !entry.hashed {
            entry.hash = hash_file(&entry.path).ok();
            entry.hashed = true;
        }
        if entry.hash == Some(source_hash) {
            return Some(entry.path.clone());
        }
    }
    None
}

fn path_occupied(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn path_key(relative: &Path) -> String {
    relative.to_string_lossy().to_lowercase()
}

fn next_available(
    base_rel: &Path,
    destination_root: &Path,
    reserved: &HashSet<String>,
) -> PathBuf {
    let parent = base_rel.parent().unwrap_or_else(|| Path::new(""));
    let file_name = base_rel
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, extension) = split_file_name(&file_name);

    let mut suffix = 1u64;
    loop {
        let candidate_name = match extension {
            Some(ext) => format!("{stem}_{suffix}.{ext}"),
            None => format!("{stem}_{suffix}"),
        };
        let candidate_rel = parent.join(candidate_name);
        let candidate_dest = destination_root.join(&candidate_rel);
        if !path_occupied(&candidate_dest) && !reserved.contains(&path_key(&candidate_rel)) {
            return candidate_rel;
        }
        suffix += 1;
    }
}

fn split_file_name(file_name: &str) -> (&str, Option<&str>) {
    match file_name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < file_name.len() => {
            (&file_name[..dot], Some(&file_name[dot + 1..]))
        }
        _ => (file_name, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::CaptureDate;
    use crate::generated::catalog::MediaKind;
    use crate::generated::layout::DEFAULT_TEMPLATE;
    use crate::layout::parse_template;
    use std::time::{Duration, UNIX_EPOCH};

    fn options(root: &Path, policy: ConflictPolicy, delete_mode: DeleteMode) -> PlanOptions {
        PlanOptions {
            destination_root: root.to_path_buf(),
            template: parse_template(DEFAULT_TEMPLATE).unwrap(),
            conflict_policy: policy,
            delete_mode,
        }
    }

    fn media_file(dir: &Path, rel_source: &str, file_name: &str, content: &[u8]) -> MediaFile {
        let source_path = dir.join("card").join(rel_source);
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(&source_path, content).unwrap();
        MediaFile {
            source_path,
            relative_source: PathBuf::from(rel_source),
            file_name: file_name.to_string(),
            size: content.len() as u64,
            modified: UNIX_EPOCH + Duration::from_secs(1_780_000_000),
            kind: MediaKind::Jpeg,
            camera: "SONY ILCE-7C".into(),
            capture_date: CaptureDate::new(2026, 12, 17).unwrap(),
        }
    }

    fn target(root: &Path, file_name: &str) -> PathBuf {
        root.join("SONY_ILCE-7C/2026/2026-12-17").join(file_name)
    }

    #[test]
    fn plans_camera_year_date_layout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"one");
        let plan = build_plan(&[file], &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep));

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].action, ActionKind::Copy);
        assert_eq!(plan.items[0].relative_destination, PathBuf::from("SONY_ILCE-7C/2026/2026-12-17/DSC00001.JPG"));
        assert_eq!(plan.items[0].destination, target(&root, "DSC00001.JPG"));
        assert_eq!(plan.summary.copy_count, 1);
        assert_eq!(plan.summary.bytes_to_copy, 3);
        assert!(!plan.items[0].delete_source);
    }

    #[test]
    fn skips_identical_destination_and_marks_delete_when_opted_in() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"same");
        let dest = target(&root, "DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"same").unwrap();

        let plan = build_plan(std::slice::from_ref(&file), &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep));
        assert_eq!(plan.items[0].action, ActionKind::SkipIdentical);
        assert_eq!(plan.summary.skip_identical_count, 1);
        assert_eq!(plan.summary.bytes_to_copy, 0);
        assert!(!plan.items[0].delete_source);
        assert_eq!(plan.summary.delete_count, 0);

        let plan = build_plan(&[file], &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::DeleteAfterVerify));
        assert_eq!(plan.items[0].action, ActionKind::SkipIdentical);
        assert!(plan.items[0].delete_source);
        assert_eq!(plan.summary.delete_count, 1);
    }

    #[test]
    fn renames_different_collisions_under_skip_identical() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"new");
        let dest = target(&root, "DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"old").unwrap();
        fs::write(target(&root, "DSC00001_1.JPG"), b"older").unwrap();

        let plan = build_plan(&[file], &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep));
        assert_eq!(plan.items[0].action, ActionKind::CopyRenamed);
        assert_eq!(plan.items[0].destination, target(&root, "DSC00001_2.JPG"));
        assert_eq!(plan.summary.copy_count, 1);
        assert_eq!(plan.summary.renamed_count, 1);
        assert_eq!(fs::read(&dest).unwrap(), b"old");
    }

    #[test]
    fn rename_policy_always_suffixes_existing_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"same");
        let dest = target(&root, "DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"same").unwrap();

        let plan = build_plan(&[file], &options(&root, ConflictPolicy::Rename, DeleteMode::Keep));
        assert_eq!(plan.items[0].action, ActionKind::CopyRenamed);
        assert_eq!(plan.items[0].destination, target(&root, "DSC00001_1.JPG"));
    }

    #[test]
    fn skip_policy_skips_existing_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"different");
        let dest = target(&root, "DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"existing").unwrap();

        let plan = build_plan(&[file], &options(&root, ConflictPolicy::Skip, DeleteMode::DeleteAfterVerify));
        assert_eq!(plan.items[0].action, ActionKind::SkipExisting);
        assert!(!plan.items[0].delete_source);
        assert_eq!(plan.summary.skip_existing_count, 1);
        assert_eq!(plan.summary.delete_count, 0);
    }

    #[test]
    fn batch_collisions_are_renamed_and_reserved_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let first = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"first");
        let second = media_file(dir.path(), "DCIM/101MSDCF/DSC00001.JPG", "DSC00001.JPG", b"second");
        let third = media_file(dir.path(), "DCIM/101MSDCF/dsc00001.jpg", "dsc00001.jpg", b"third");

        let plan = build_plan(
            &[third, second, first],
            &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep),
        );
        assert_eq!(plan.items.len(), 3);
        assert_eq!(plan.items[0].relative_destination, PathBuf::from("SONY_ILCE-7C/2026/2026-12-17/DSC00001.JPG"));
        assert_eq!(plan.items[1].relative_destination, PathBuf::from("SONY_ILCE-7C/2026/2026-12-17/DSC00001_1.JPG"));
        assert_eq!(plan.items[2].relative_destination, PathBuf::from("SONY_ILCE-7C/2026/2026-12-17/dsc00001_2.jpg"));
        assert_eq!(plan.items[1].action, ActionKind::CopyRenamed);
        assert_eq!(plan.items[2].action, ActionKind::CopyRenamed);
        assert_eq!(plan.summary.renamed_count, 2);
    }

    #[test]
    fn delete_flag_is_set_for_copies_when_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"one");
        let plan = build_plan(&[file], &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::DeleteAfterVerify));
        assert_eq!(plan.items[0].action, ActionKind::Copy);
        assert!(plan.items[0].delete_source);
        assert_eq!(plan.summary.delete_count, 1);
    }

    #[test]
    fn splits_extensions_for_suffixes() {
        assert_eq!(split_file_name("DSC00001.JPG"), ("DSC00001", Some("JPG")));
        assert_eq!(split_file_name("README"), ("README", None));
        assert_eq!(split_file_name(".hidden"), (".hidden", None));
    }

    fn leaf(root: &Path) -> PathBuf {
        root.join("SONY_ILCE-7C/2026/2026-12-17")
    }

    fn archive(root: &Path) -> PathBuf {
        leaf(root).join(ARCHIVE_DIR_NAME)
    }

    fn write_archive_file(root: &Path, name: &str, content: &[u8]) -> PathBuf {
        let path = archive(root).join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn skips_photo_when_missing_target_has_identical_archive_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"archived");
        let archived_path = write_archive_file(&root, "DSC00001.JPG", b"archived");

        for policy in [ConflictPolicy::SkipIdentical, ConflictPolicy::Rename, ConflictPolicy::Skip] {
            let plan = build_plan(
                std::slice::from_ref(&file),
                &options(&root, policy, DeleteMode::DeleteAfterVerify),
            );
            assert_eq!(plan.items.len(), 1);
            assert_eq!(plan.items[0].action, ActionKind::SkipArchived, "policy {policy:?}");
            assert_eq!(plan.items[0].destination, archived_path);
            assert_eq!(
                plan.items[0].relative_destination,
                PathBuf::from("SONY_ILCE-7C/2026/2026-12-17/_archive/DSC00001.JPG")
            );
            assert_eq!(plan.items[0].target_dir, leaf(&root));
            assert!(!plan.items[0].delete_source, "archive matches must never delete sources");
            assert_eq!(plan.summary.skip_archived_count, 1);
            assert_eq!(plan.summary.copy_count, 0);
            assert_eq!(plan.summary.bytes_to_copy, 0);
            assert_eq!(plan.summary.delete_count, 0);
        }
    }

    #[test]
    fn recognizes_renamed_archived_copy_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"same bytes");
        let archived_path = write_archive_file(&root, "moved-photo.JPG", b"same bytes");

        let plan = build_plan(
            &[file],
            &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep),
        );
        assert_eq!(plan.items[0].action, ActionKind::SkipArchived);
        assert_eq!(plan.items[0].destination, archived_path);
    }

    #[test]
    fn ignores_archive_copy_with_different_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"new content");
        write_archive_file(&root, "DSC00001.JPG", b"old content");

        let plan = build_plan(
            &[file],
            &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep),
        );
        assert_eq!(plan.items[0].action, ActionKind::Copy);
        assert_eq!(plan.items[0].destination, target(&root, "DSC00001.JPG"));
        assert_eq!(plan.summary.skip_archived_count, 0);
    }

    #[test]
    fn existing_normal_target_takes_precedence_over_archive_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"same");
        let dest = target(&root, "DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"same").unwrap();
        write_archive_file(&root, "DSC00001.JPG", b"same");

        let plan = build_plan(
            std::slice::from_ref(&file),
            &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::DeleteAfterVerify),
        );
        assert_eq!(plan.items[0].action, ActionKind::SkipIdentical);
        assert_eq!(plan.items[0].destination, dest);
        assert!(plan.items[0].delete_source);
        assert_eq!(plan.summary.skip_identical_count, 1);
        assert_eq!(plan.summary.skip_archived_count, 0);
    }

    #[test]
    fn ignores_hidden_files_subdirectories_and_symlinks_in_archive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"same");
        write_archive_file(&root, ".hidden.JPG", b"same");
        write_archive_file(&root, "nested/DSC00001.JPG", b"same");

        #[cfg(unix)]
        {
            let archive_dir = archive(&root);
            fs::create_dir_all(&archive_dir).unwrap();
            std::os::unix::fs::symlink(&file.source_path, archive_dir.join("link.JPG")).unwrap();
        }

        let plan = build_plan(
            &[file],
            &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep),
        );
        assert_eq!(plan.items[0].action, ActionKind::Copy);
        assert_eq!(plan.summary.skip_archived_count, 0);
    }

    #[test]
    fn matches_the_identical_file_among_same_sized_archive_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = media_file(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", "DSC00001.JPG", b"target-content");
        write_archive_file(&root, "a_first.JPG", b"different-cont");
        let matching = write_archive_file(&root, "b_second.JPG", b"target-content");

        let plan = build_plan(
            &[file],
            &options(&root, ConflictPolicy::SkipIdentical, DeleteMode::Keep),
        );
        assert_eq!(plan.items[0].action, ActionKind::SkipArchived);
        assert_eq!(plan.items[0].destination, matching);
    }
}
