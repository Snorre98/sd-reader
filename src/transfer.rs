use std::collections::HashSet;
use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tempfile::Builder;

use crate::generated::policies::ARCHIVE_DIR_NAME;
use crate::hash::{files_identical, hash_file};
use crate::plan::{ActionKind, TransferPlan};

const COPY_BUFFER_SIZE: usize = 256 * 1024;
const TEMP_PREFIX: &str = ".sd-reader-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStatus {
    Copied {
        renamed: bool,
        source_deleted: bool,
        delete_error: Option<String>,
    },
    SkippedIdentical {
        source_deleted: bool,
        delete_error: Option<String>,
    },
    SkippedExisting,
    /// The normal target is missing, but an identical file is in `_archive`.
    SkippedArchived,
    Failed {
        error: String,
    },
}

impl FileStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Copied { renamed: true, .. } => "Copied (renamed)".into(),
            Self::Copied { .. } => "Copied".into(),
            Self::SkippedIdentical { .. } => "Skipped identical".into(),
            Self::SkippedExisting => "Skipped existing".into(),
            Self::SkippedArchived => "Already archived".into(),
            Self::Failed { .. } => "Failed".into(),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Copied {
                delete_error: Some(err),
                ..
            }
            | Self::SkippedIdentical {
                delete_error: Some(err),
                ..
            } => Some(format!("source not deleted: {err}")),
            Self::Failed { error } => Some(error.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileResult {
    pub index: usize,
    pub file_name: String,
    pub status: FileStatus,
}

#[derive(Debug, Clone)]
pub enum ExecutionEvent {
    FileStarted {
        index: usize,
        total: usize,
        file_name: String,
        file_bytes: u64,
    },
    Progress {
        index: usize,
        file_done: u64,
        total_done: u64,
        total_bytes: u64,
    },
    FileFinished(FileResult),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveError {
    pub folder: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExecutionSummary {
    pub total_items: usize,
    pub copied: usize,
    pub renamed: usize,
    pub skipped_identical: usize,
    pub skipped_existing: usize,
    pub skipped_archived: usize,
    pub deleted_sources: usize,
    pub failed: usize,
    pub bytes_copied: u64,
    pub results: Vec<FileResult>,
    pub archive_errors: Vec<ArchiveError>,
    pub cancelled: bool,
}

impl ExecutionSummary {
    pub fn completed_files(&self) -> usize {
        self.results.len()
    }

    pub fn delete_errors(&self) -> usize {
        self.results
            .iter()
            .filter(|result| result.status.detail().is_some() && !result.status.failed())
            .count()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    #[error("transfer cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("verification failed: {0}")]
    Verification(String),
}

/// Copies one file through a hidden temporary sibling, verifies the written
/// content with BLAKE3, preserves the source modification time, and atomically
/// moves the result into place without overwriting an existing destination.
///
/// On error or cancellation the temporary file is removed automatically.
pub fn copy_verified<P>(
    source: &Path,
    destination: &Path,
    cancel: &AtomicBool,
    mut on_progress: P,
) -> Result<(), CopyError>
where
    P: FnMut(u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(CopyError::Cancelled);
    }

    let source_meta = fs::metadata(source)?;
    if !source_meta.is_file() {
        return Err(CopyError::Verification(
            "source is not a regular file".into(),
        ));
    }
    let modified = source_meta.modified()?;

    let parent = destination.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;

    let mut temp = Builder::new()
        .prefix(TEMP_PREFIX)
        .suffix(".part")
        .tempfile_in(parent)?;

    let mut reader = File::open(source)?;
    let mut buffer = vec![0u8; COPY_BUFFER_SIZE];
    let mut hasher = blake3::Hasher::new();
    let mut written = 0u64;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CopyError::Cancelled);
        }
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        temp.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        written += read as u64;
        on_progress(written);
    }
    on_progress(written);

    temp.flush()?;
    temp.as_file().sync_all()?;

    let expected_hash = hasher.finalize();
    let written_hash = hash_file(temp.path())?;
    if expected_hash != written_hash {
        return Err(CopyError::Verification(
            "written copy does not match the source digest".into(),
        ));
    }

    temp.as_file()
        .set_times(FileTimes::new().set_modified(modified))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o644))?;
    }

    temp.persist_noclobber(destination)
        .map_err(|err| CopyError::Io(err.error))?;
    Ok(())
}

/// Executes a transfer plan sequentially, reporting progress through `emit`.
///
/// Per-file errors are recorded and the remaining files continue. Cancellation
/// is cooperative and checked before each file and between copy chunks.
pub fn execute_plan<F>(
    plan: &TransferPlan,
    cancel: &AtomicBool,
    emit: &mut F,
) -> ExecutionSummary
where
    F: FnMut(ExecutionEvent) + ?Sized,
{
    let total_items = plan.items.len();
    let total_bytes = plan.summary.bytes_to_copy;
    let mut total_done = 0u64;
    let mut summary = ExecutionSummary {
        total_items,
        ..ExecutionSummary::default()
    };
    let mut ensured_folders: HashSet<PathBuf> = HashSet::new();

    for (index, item) in plan.items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }

        // Every leaf folder reached by the plan gets its staging archive,
        // even when all of its files are skipped. Failures are non-fatal.
        if ensured_folders.insert(item.target_dir.clone())
            && let Err(message) = ensure_archive_dir(&item.target_dir)
        {
            summary.archive_errors.push(ArchiveError {
                folder: item.target_dir.clone(),
                message,
            });
        }

        match item.action {
            ActionKind::Copy | ActionKind::CopyRenamed => {
                let renamed = item.action == ActionKind::CopyRenamed;
                emit(ExecutionEvent::FileStarted {
                    index,
                    total: total_items,
                    file_name: item.file_name.clone(),
                    file_bytes: item.size,
                });

                let base_done = total_done;
                let result = copy_verified(&item.source, &item.destination, cancel, |file_done| {
                    emit(ExecutionEvent::Progress {
                        index,
                        file_done,
                        total_done: base_done + file_done,
                        total_bytes,
                    });
                });

                match result {
                    Ok(()) => {
                        total_done += item.size;
                        let (source_deleted, delete_error) = if item.delete_source {
                            delete_source_after_copy(&item.source)
                        } else {
                            (false, None)
                        };
                        if source_deleted {
                            summary.deleted_sources += 1;
                        }
                        summary.copied += 1;
                        summary.bytes_copied += item.size;
                        if renamed {
                            summary.renamed += 1;
                        }
                        let status = FileStatus::Copied {
                            renamed,
                            source_deleted,
                            delete_error,
                        };
                        record_result(
                            &mut summary,
                            emit,
                            FileResult {
                                index,
                                file_name: item.file_name.clone(),
                                status,
                            },
                        );
                    }
                    Err(CopyError::Cancelled) => {
                        summary.cancelled = true;
                        break;
                    }
                    Err(err) => {
                        summary.failed += 1;
                        record_result(
                            &mut summary,
                            emit,
                            FileResult {
                                index,
                                file_name: item.file_name.clone(),
                                status: FileStatus::Failed {
                                    error: format!("{err}"),
                                },
                            },
                        );
                    }
                }
            }
            ActionKind::SkipIdentical => {
                let (source_deleted, delete_error) = if item.delete_source {
                    delete_verified_duplicate(&item.source, &item.destination)
                } else {
                    (false, None)
                };
                if source_deleted {
                    summary.deleted_sources += 1;
                }
                summary.skipped_identical += 1;
                record_result(
                    &mut summary,
                    emit,
                    FileResult {
                        index,
                        file_name: item.file_name.clone(),
                        status: FileStatus::SkippedIdentical {
                            source_deleted,
                            delete_error,
                        },
                    },
                );
            }
            ActionKind::SkipExisting => {
                summary.skipped_existing += 1;
                record_result(
                    &mut summary,
                    emit,
                    FileResult {
                        index,
                        file_name: item.file_name.clone(),
                        status: FileStatus::SkippedExisting,
                    },
                );
            }
            ActionKind::SkipArchived => {
                summary.skipped_archived += 1;
                record_result(
                    &mut summary,
                    emit,
                    FileResult {
                        index,
                        file_name: item.file_name.clone(),
                        status: FileStatus::SkippedArchived,
                    },
                );
            }
        }
    }

    summary
}

/// Ensures `folder/_archive` exists as a real, empty-or-existing directory.
///
/// Never follows symlinks and never overwrites a non-directory entry. Existing
/// archive contents are left untouched.
fn ensure_archive_dir(folder: &Path) -> Result<(), String> {
    fs::create_dir_all(folder)
        .map_err(|err| format!("cannot create folder {}: {err}", folder.display()))?;
    let archive = folder.join(ARCHIVE_DIR_NAME);
    match fs::symlink_metadata(&archive) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err(format!(
            "{} exists but is not a plain directory; staging folder not created",
            archive.display()
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => match fs::create_dir(&archive) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                match fs::symlink_metadata(&archive) {
                    Ok(meta) if meta.file_type().is_dir() => Ok(()),
                    Ok(_) => Err(format!(
                        "{} exists but is not a plain directory; staging folder not created",
                        archive.display()
                    )),
                    Err(err) => Err(format!(
                        "cannot inspect {}: {err}; staging folder not created",
                        archive.display()
                    )),
                }
            }
            Err(err) => Err(format!(
                "cannot create {}: {err}; staging folder not created",
                archive.display()
            )),
        },
        Err(err) => Err(format!(
            "cannot inspect {}: {err}; staging folder not created",
            archive.display()
        )),
    }
}

fn record_result<F>(summary: &mut ExecutionSummary, emit: &mut F, result: FileResult)
where
    F: FnMut(ExecutionEvent) + ?Sized,
{
    emit(ExecutionEvent::FileFinished(result.clone()));
    summary.results.push(result);
}

fn delete_source_after_copy(source: &Path) -> (bool, Option<String>) {
    match fs::remove_file(source) {
        Ok(()) => (true, None),
        Err(err) => (false, Some(format!("could not remove source: {err}"))),
    }
}

fn delete_verified_duplicate(source: &Path, destination: &Path) -> (bool, Option<String>) {
    match files_identical(source, destination) {
        Ok(true) => delete_source_after_copy(source),
        Ok(false) => (
            false,
            Some("source no longer matches the destination copy; not deleted".into()),
        ),
        Err(err) => (
            false,
            Some(format!("could not verify duplicate before deletion: {err}")),
        ),
    }
}

/// Checks that the destination filesystem has room for all planned copies.
pub fn ensure_space_for_plan(plan: &TransferPlan) -> Result<(), String> {
    let needed = plan.summary.bytes_to_copy;
    if needed == 0 {
        return Ok(());
    }
    let probe = nearest_existing_ancestor(&plan.destination_root);
    let available = fs2::available_space(&probe)
        .map_err(|err| format!("cannot determine free space for {}: {err}", probe.display()))?;
    if available < needed {
        return Err(format!(
            "not enough free space in {}: need {}, available {}",
            probe.display(),
            human_bytes(needed),
            human_bytes(available)
        ));
    }
    Ok(())
}

fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    loop {
        if current.exists() {
            return current;
        }
        match current.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => current = parent.to_path_buf(),
            _ => return PathBuf::from("."),
        }
    }
}

/// Formats a byte count for display.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CaptureDate, MediaFile};
    use crate::generated::catalog::MediaKind;
    use crate::generated::layout::DEFAULT_TEMPLATE;
    use crate::generated::policies::{ConflictPolicy, DeleteMode};
    use crate::layout::parse_template;
    use crate::plan::{PlanOptions, build_plan};
    use std::time::{Duration, UNIX_EPOCH};

    fn write_source(dir: &Path, rel_source: &str, content: &[u8]) -> MediaFile {
        let source_path = dir.join("card").join(rel_source);
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(&source_path, content).unwrap();
        MediaFile {
            source_path,
            relative_source: PathBuf::from(rel_source),
            file_name: PathBuf::from(rel_source)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            size: content.len() as u64,
            modified: UNIX_EPOCH + Duration::from_secs(1_780_000_000),
            kind: MediaKind::Jpeg,
            camera: "SONY ILCE-7C".into(),
            capture_date: CaptureDate::new(2026, 12, 17).unwrap(),
        }
    }

    fn plan_for(
        files: &[MediaFile],
        root: &Path,
        delete_mode: DeleteMode,
    ) -> TransferPlan {
        build_plan(
            files,
            &PlanOptions {
                destination_root: root.to_path_buf(),
                template: parse_template(DEFAULT_TEMPLATE).unwrap(),
                conflict_policy: ConflictPolicy::SkipIdentical,
                delete_mode,
            },
        )
    }

    fn collect_events<F>(f: F) -> (ExecutionSummary, Vec<ExecutionEvent>)
    where
        F: FnOnce(&mut dyn FnMut(ExecutionEvent)) -> ExecutionSummary,
    {
        let mut events = Vec::new();
        let summary = {
            let mut emit = |event: ExecutionEvent| events.push(event);
            f(&mut emit)
        };
        (summary, events)
    }

    fn temp_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(TEMP_PREFIX))
            .collect()
    }

    #[test]
    fn copies_verifies_and_preserves_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"photo-bytes");
        let source_mtime = UNIX_EPOCH + Duration::from_secs(1_700_000_123);
        File::options()
            .write(true)
            .open(&file.source_path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(source_mtime))
            .unwrap();
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::Keep);
        let cancel = AtomicBool::new(false);

        let (summary, events) = collect_events(|emit| execute_plan(&plan, &cancel, emit));

        assert!(!summary.cancelled);
        assert_eq!(summary.copied, 1);
        assert_eq!(summary.failed, 0);
        assert_eq!(summary.bytes_copied, 11);
        let dest = plan.items[0].destination.clone();
        assert_eq!(fs::read(&dest).unwrap(), b"photo-bytes");
        assert!(file.source_path.exists());
        let dest_mtime = fs::metadata(&dest).unwrap().modified().unwrap();
        assert_eq!(dest_mtime, source_mtime);
        assert!(events.iter().any(|e| matches!(e, ExecutionEvent::Progress { .. })));
        assert!(events.iter().any(|e| matches!(e, ExecutionEvent::FileFinished(_))));
        assert!(temp_files(dest.parent().unwrap()).is_empty());
    }

    #[test]
    fn no_clobber_protects_existing_file_created_after_planning() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"new");
        let plan = plan_for(&[file], &root, DeleteMode::Keep);
        let dest = plan.items[0].destination.clone();
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"appeared-later").unwrap();
        let cancel = AtomicBool::new(false);

        let mut events = Vec::new();
        let summary = execute_plan(&plan, &cancel, &mut |event| events.push(event));

        assert_eq!(summary.failed, 1);
        assert_eq!(summary.copied, 0);
        assert_eq!(fs::read(&dest).unwrap(), b"appeared-later");
        assert!(temp_files(dest.parent().unwrap()).is_empty());
        match &summary.results[0].status {
            FileStatus::Failed { error } => assert!(!error.is_empty()),
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn cancellation_cleans_up_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("big.bin");
        let content = vec![7u8; COPY_BUFFER_SIZE * 2 + 10];
        fs::write(&source, &content).unwrap();
        let dest_dir = dir.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();
        let dest = dest_dir.join("big.bin");
        let cancel = AtomicBool::new(false);

        let result = copy_verified(&source, &dest, &cancel, |_done| {
            cancel.store(true, Ordering::Relaxed);
        });

        assert!(matches!(result, Err(CopyError::Cancelled)));
        assert!(!dest.exists());
        assert!(temp_files(&dest_dir).is_empty());
    }

    #[test]
    fn cancellation_stops_before_remaining_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let first = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"one");
        let second = write_source(dir.path(), "DCIM/100MSDCF/DSC00002.JPG", b"two");
        let plan = plan_for(&[first, second], &root, DeleteMode::Keep);
        let cancel = AtomicBool::new(true);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert!(summary.cancelled);
        assert_eq!(summary.results.len(), 0);
        assert!(!root.exists());
    }

    #[test]
    fn delete_mode_removes_source_after_verified_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"one");
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::DeleteAfterVerify);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.copied, 1);
        assert_eq!(summary.deleted_sources, 1);
        assert!(!file.source_path.exists());
        assert!(plan.items[0].destination.exists());
    }

    #[test]
    fn delete_mode_removes_verified_identical_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"same");
        let dest = root.join("SONY_ILCE-7C/2026/2026-12-17/DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"same").unwrap();
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::DeleteAfterVerify);
        assert_eq!(plan.items[0].action, ActionKind::SkipIdentical);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.skipped_identical, 1);
        assert_eq!(summary.deleted_sources, 1);
        assert!(!file.source_path.exists());
    }

    #[test]
    fn identical_duplicate_is_not_deleted_if_destination_changed_after_planning() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"same");
        let dest = root.join("SONY_ILCE-7C/2026/2026-12-17/DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"same").unwrap();
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::DeleteAfterVerify);
        fs::write(&dest, b"changed").unwrap();
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.deleted_sources, 0);
        assert!(file.source_path.exists());
        assert!(summary.results[0].status.detail().is_some());
    }

    #[test]
    fn per_file_failure_does_not_stop_the_batch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let first = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"one");
        let second = write_source(dir.path(), "DCIM/100MSDCF/DSC00002.JPG", b"two");
        let plan = plan_for(&[first.clone(), second.clone()], &root, DeleteMode::Keep);
        fs::remove_file(&first.source_path).unwrap();
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.failed, 1);
        assert_eq!(summary.copied, 1);
        assert_eq!(summary.results.len(), 2);
        assert!(summary.results[0].status.failed());
        assert!(second.source_path.exists());
    }

    #[test]
    fn space_check_reports_shortfall() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"one");
        let mut plan = plan_for(&[file], &root, DeleteMode::Keep);
        assert!(ensure_space_for_plan(&plan).is_ok());

        plan.summary.bytes_to_copy = u64::MAX;
        let err = ensure_space_for_plan(&plan).unwrap_err();
        assert!(err.contains("not enough free space"), "{err}");
    }

    #[test]
    fn formats_human_bytes() {
        assert_eq!(human_bytes(12), "12 B");
        assert_eq!(human_bytes(2048), "2.0 KiB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MiB");
    }

    fn leaf(root: &Path) -> PathBuf {
        root.join("SONY_ILCE-7C/2026/2026-12-17")
    }

    fn archive(root: &Path) -> PathBuf {
        leaf(root).join(ARCHIVE_DIR_NAME)
    }

    fn dir_entries(path: &Path) -> Vec<String> {
        fs::read_dir(path)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn creates_empty_archive_in_each_leaf_folder_but_not_parent_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let first = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"one");
        let mut second = write_source(dir.path(), "DCIM/100MSDCF/DSC00002.JPG", b"two");
        second.capture_date = CaptureDate::new(2026, 12, 18).unwrap();
        let plan = plan_for(&[first, second], &root, DeleteMode::Keep);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.copied, 2);
        assert!(summary.archive_errors.is_empty());
        assert_eq!(dir_entries(&archive(&root)), Vec::<String>::new());

        let next_day = root.join("SONY_ILCE-7C/2026/2026-12-18");
        assert!(next_day.join(ARCHIVE_DIR_NAME).is_dir());
        assert_eq!(dir_entries(&next_day.join(ARCHIVE_DIR_NAME)), Vec::<String>::new());

        // No staging folders in the camera, year or destination root folders.
        assert!(!root.join(ARCHIVE_DIR_NAME).exists());
        assert!(!root.join("SONY_ILCE-7C").join(ARCHIVE_DIR_NAME).exists());
        assert!(!root.join("SONY_ILCE-7C/2026").join(ARCHIVE_DIR_NAME).exists());
    }

    #[test]
    fn creates_archive_in_folder_whose_files_are_all_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"same");
        let dest = leaf(&root).join("DSC00001.JPG");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"same").unwrap();
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::Keep);
        assert_eq!(plan.items[0].action, ActionKind::SkipIdentical);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.skipped_identical, 1);
        assert_eq!(summary.copied, 0);
        assert!(summary.archive_errors.is_empty());
        assert!(archive(&root).is_dir());
        assert_eq!(dir_entries(&archive(&root)), Vec::<String>::new());
    }

    #[test]
    fn preserves_existing_archive_contents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"new photo");
        let archive_dir = archive(&root);
        fs::create_dir_all(&archive_dir).unwrap();
        fs::write(archive_dir.join("keep.JPG"), b"do not touch").unwrap();
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::Keep);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.copied, 1);
        assert!(summary.archive_errors.is_empty());
        assert_eq!(fs::read(archive_dir.join("keep.JPG")).unwrap(), b"do not touch");
        assert_eq!(fs::read(leaf(&root).join("DSC00001.JPG")).unwrap(), b"new photo");
    }

    #[test]
    fn archived_copy_is_skipped_without_copying_or_deleting_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"archived bytes");
        let archive_dir = archive(&root);
        fs::create_dir_all(&archive_dir).unwrap();
        fs::write(archive_dir.join("renamed.JPG"), b"archived bytes").unwrap();
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::DeleteAfterVerify);
        assert_eq!(plan.items[0].action, ActionKind::SkipArchived);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.skipped_archived, 1);
        assert_eq!(summary.copied, 0);
        assert_eq!(summary.deleted_sources, 0);
        assert!(summary.archive_errors.is_empty());
        assert_eq!(summary.results[0].status, FileStatus::SkippedArchived);
        assert!(file.source_path.exists());
        assert!(!leaf(&root).join("DSC00001.JPG").exists());
        assert!(archive_dir.join("renamed.JPG").exists());
    }

    #[test]
    fn archive_creation_failure_is_reported_and_copy_continues() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let leaf_dir = leaf(&root);
        fs::create_dir_all(&leaf_dir).unwrap();
        fs::write(leaf_dir.join(ARCHIVE_DIR_NAME), b"blocking file").unwrap();
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"photo");
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::Keep);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.copied, 1);
        assert_eq!(summary.failed, 0);
        assert_eq!(summary.archive_errors.len(), 1);
        assert_eq!(summary.archive_errors[0].folder, leaf_dir);
        assert!(summary.archive_errors[0].message.contains("not a plain directory"));
        assert_eq!(
            fs::read(leaf_dir.join(ARCHIVE_DIR_NAME)).unwrap(),
            b"blocking file"
        );
        assert!(leaf_dir.join("DSC00001.JPG").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_archive_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Pictures");
        let leaf_dir = leaf(&root);
        fs::create_dir_all(&leaf_dir).unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, leaf_dir.join(ARCHIVE_DIR_NAME)).unwrap();
        let file = write_source(dir.path(), "DCIM/100MSDCF/DSC00001.JPG", b"photo");
        let plan = plan_for(std::slice::from_ref(&file), &root, DeleteMode::Keep);
        let cancel = AtomicBool::new(false);

        let mut emit = |_event: ExecutionEvent| {};
        let summary = execute_plan(&plan, &cancel, &mut emit);

        assert_eq!(summary.copied, 1);
        assert_eq!(summary.archive_errors.len(), 1);
        assert!(dir_entries(&elsewhere).is_empty());
        assert!(leaf_dir.join("DSC00001.JPG").exists());
    }
}
