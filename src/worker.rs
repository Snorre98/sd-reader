use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::SystemTime;

use walkdir::{DirEntry, WalkDir};

use crate::discover::SourceCard;
use crate::domain::MediaFile;
use crate::generated::catalog::kind_for_extension;
use crate::metadata::extract_metadata;
use crate::plan::{PlanOptions, PlanSummary, build_plan};
use crate::transfer::{ExecutionEvent, ExecutionSummary, ensure_space_for_plan, execute_plan};

/// Events sent from background workers to the UI event loop.
#[derive(Debug, Clone)]
pub enum WorkerEvent {
    ScanProgress {
        found: usize,
    },
    ScanSucceeded {
        source: SourceCard,
        files: Vec<MediaFile>,
        warnings: Vec<String>,
    },
    ScanFailed {
        error: String,
    },
    PlanPrepared {
        summary: PlanSummary,
    },
    PlanFailed {
        error: String,
    },
    TransferEvent(ExecutionEvent),
    TransferFinished {
        summary: ExecutionSummary,
    },
    TransferCancelled,
}

/// Spawns a scan worker for one source card.
pub fn spawn_scan(
    source: SourceCard,
    tx: Sender<WorkerEvent>,
    cancel: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let result = scan_directory(&source, &cancel, |found| {
            let _ = tx.send(WorkerEvent::ScanProgress { found });
        });
        match result {
            Ok((files, warnings)) => {
                if cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(WorkerEvent::ScanFailed {
                        error: "Scan cancelled".into(),
                    });
                } else {
                    let _ = tx.send(WorkerEvent::ScanSucceeded {
                        source,
                        files,
                        warnings,
                    });
                }
            }
            Err(error) => {
                let _ = tx.send(WorkerEvent::ScanFailed { error });
            }
        }
    })
}

/// Scans a mounted card's DCIM tree for supported images.
///
/// Dotfiles and dot-directories (including macOS AppleDouble `._*` files and
/// `.Spotlight-V100`) are ignored. Unreadable entries become warnings.
pub fn scan_directory(
    source: &SourceCard,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize),
) -> Result<(Vec<MediaFile>, Vec<String>), String> {
    fs::read_dir(&source.dcim).map_err(|err| {
        format!(
            "Cannot read DCIM folder {}: {err}",
            source.dcim.display()
        )
    })?;

    let mut files = Vec::new();
    let mut warnings = Vec::new();
    let mut found = 0usize;

    let walker = WalkDir::new(&source.dcim)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(is_visible_entry);

    for entry in walker {
        if cancel.load(Ordering::Relaxed) {
            return Err("Scan cancelled".into());
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                warnings.push(format!("Skipped unreadable entry: {err}"));
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
            continue;
        };
        let Some(kind) = kind_for_extension(extension) else {
            continue;
        };
        let Some(file_name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
        else {
            warnings.push(format!(
                "Skipped file with a non-UTF-8 name: {}",
                path.display()
            ));
            continue;
        };
        let metadata = match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => continue,
            Err(err) => {
                warnings.push(format!("Skipped {}: {err}", path.display()));
                continue;
            }
        };
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(err) => {
                warnings.push(format!(
                    "Using epoch fallback date for {}: {err}",
                    path.display()
                ));
                SystemTime::UNIX_EPOCH
            }
        };

        let extracted = extract_metadata(path, modified);
        let relative_source = path
            .strip_prefix(&source.root)
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(&file_name));

        files.push(MediaFile {
            source_path: path.to_path_buf(),
            relative_source,
            file_name,
            size: metadata.len(),
            modified,
            kind,
            camera: extracted.camera,
            capture_date: extracted.capture_date,
        });

        found += 1;
        if found == 1 || found.is_multiple_of(8) {
            on_progress(found);
        }
    }

    files.sort_by(|a, b| a.relative_source.cmp(&b.relative_source));
    Ok((files, warnings))
}

fn is_visible_entry(entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    !entry.file_name().to_string_lossy().starts_with('.')
}

/// Spawns a worker that plans and executes a transfer job.
pub fn spawn_transfer(
    files: Vec<MediaFile>,
    options: PlanOptions,
    tx: Sender<WorkerEvent>,
    cancel: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        if cancel.load(Ordering::Relaxed) {
            let _ = tx.send(WorkerEvent::TransferCancelled);
            return;
        }

        let plan = build_plan(&files, &options);

        if cancel.load(Ordering::Relaxed) {
            let _ = tx.send(WorkerEvent::TransferCancelled);
            return;
        }

        if let Err(error) = ensure_space_for_plan(&plan) {
            let _ = tx.send(WorkerEvent::PlanFailed { error });
            return;
        }

        let summary = plan.summary;
        if tx.send(WorkerEvent::PlanPrepared { summary }).is_err() {
            return;
        }

        let mut emit = |event: ExecutionEvent| {
            let _ = tx.send(WorkerEvent::TransferEvent(event));
        };
        let summary = execute_plan(&plan, &cancel, &mut emit);
        let _ = tx.send(WorkerEvent::TransferFinished { summary });
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::catalog::MediaKind;
    use crate::generated::layout::DEFAULT_TEMPLATE;
    use crate::generated::policies::{ConflictPolicy, DeleteMode};
    use crate::layout::parse_template;
    use std::sync::mpsc;
    use std::time::Duration;

    fn card_with_files() -> (tempfile::TempDir, SourceCard) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("card");
        let dcim = root.join("DCIM");
        fs::create_dir_all(dcim.join("100MSDCF")).unwrap();
        fs::create_dir_all(dcim.join(".hidden")).unwrap();
        fs::write(dcim.join("100MSDCF/DSC00002.JPG"), b"two").unwrap();
        fs::write(dcim.join("100MSDCF/DSC00001.JPG"), b"one").unwrap();
        fs::write(dcim.join("100MSDCF/._DSC00001.JPG"), b"appledouble").unwrap();
        fs::write(dcim.join("100MSDCF/.hidden.JPG"), b"hidden").unwrap();
        fs::write(dcim.join("100MSDCF/NOTES.TXT"), b"text").unwrap();
        fs::write(dcim.join(".hidden/DSF9999.JPG"), b"hidden dir").unwrap();
        fs::write(dcim.join("100MSDCF/DSC00003.ARW"), b"raw").unwrap();
        fs::create_dir_all(root.join("PRIVATE")).unwrap();
        fs::write(root.join("PRIVATE/OTHER.JPG"), b"outside dcim").unwrap();

        let source = SourceCard {
            root,
            dcim,
            name: "card".into(),
            removable: true,
        };
        (dir, source)
    }

    #[test]
    fn scan_ignores_hidden_and_unsupported_files() {
        let (_dir, source) = card_with_files();
        let cancel = AtomicBool::new(false);
        let (files, warnings) = scan_directory(&source, &cancel, |_| {}).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<&str> = files.iter().map(|f| f.file_name.as_str()).collect();
        assert_eq!(names, vec!["DSC00001.JPG", "DSC00002.JPG", "DSC00003.ARW"]);
        assert_eq!(files[0].kind, MediaKind::Jpeg);
        assert_eq!(files[2].kind, MediaKind::Raw);
        assert_eq!(files[0].relative_source, PathBuf::from("DCIM/100MSDCF/DSC00001.JPG"));
        assert_eq!(files[0].camera, "Unknown Camera");
        assert_eq!(files[0].size, 3);
    }

    #[test]
    fn scan_handles_missing_dcim_as_error() {
        let dir = tempfile::tempdir().unwrap();
        let source = SourceCard {
            root: dir.path().to_path_buf(),
            dcim: dir.path().join("DCIM"),
            name: "missing".into(),
            removable: false,
        };
        let cancel = AtomicBool::new(false);
        assert!(scan_directory(&source, &cancel, |_| {}).is_err());
    }

    #[test]
    fn transfer_worker_emits_plan_prepared_and_finishes() {
        let (dir, source) = card_with_files();
        let files = {
            let cancel = AtomicBool::new(false);
            scan_directory(&source, &cancel, |_| {}).unwrap().0
        };
        let destination = dir.path().join("Pictures");
        let options = PlanOptions {
            destination_root: destination.clone(),
            template: parse_template(DEFAULT_TEMPLATE).unwrap(),
            conflict_policy: ConflictPolicy::SkipIdentical,
            delete_mode: DeleteMode::Keep,
        };
        let (tx, rx) = mpsc::channel();
        let handle = spawn_transfer(files, options, tx, Arc::new(AtomicBool::new(false)));

        let mut events = Vec::new();
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(5)) {
            events.push(event);
        }
        handle.join().unwrap();

        assert!(matches!(events[0], WorkerEvent::PlanPrepared { summary } if summary.copy_count == 3));
        let finished = events
            .iter()
            .find_map(|event| match event {
                WorkerEvent::TransferFinished { summary } => Some(summary.clone()),
                _ => None,
            })
            .expect("finish event");
        assert_eq!(finished.copied, 3);
        assert_eq!(finished.failed, 0);
        assert!(destination.join("Unknown_Camera").exists());
    }

    #[test]
    fn transfer_worker_reports_cancellation_before_planning() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let options = PlanOptions {
            destination_root: dir.path().join("Pictures"),
            template: parse_template(DEFAULT_TEMPLATE).unwrap(),
            conflict_policy: ConflictPolicy::SkipIdentical,
            delete_mode: DeleteMode::Keep,
        };
        let handle = spawn_transfer(Vec::new(), options, tx, Arc::new(AtomicBool::new(true)));
        handle.join().unwrap();
        let event = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(event, WorkerEvent::TransferCancelled));
    }
}
