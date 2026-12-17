use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::config::resolve_destination;
use crate::discover::{DiscoveryReport, discover_sources, SourceCard};
use crate::domain::MediaFile;
use crate::generated::layout::DEFAULT_TEMPLATE;
use crate::generated::policies::{
    ConflictPolicy, DEFAULT_CONFLICT_POLICY, DEFAULT_DELETE_MODE, DEFAULT_DESTINATION, DeleteMode,
};
use crate::generated::workflow::{INITIAL_PHASE, Phase, PhaseEvent, advance};
use crate::layout::{LayoutTemplate, parse_template, preview_relative_path, render_for};
use crate::plan::{PlanOptions, PlanSummary};
use crate::transfer::{ExecutionEvent, ExecutionSummary, FileResult};
use crate::worker::WorkerEvent;

/// Runtime configuration assembled from CLI arguments and generated defaults.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub destination: PathBuf,
    pub layout_raw: String,
    pub conflict_policy: ConflictPolicy,
    pub delete_mode: DeleteMode,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            destination: resolve_destination(DEFAULT_DESTINATION),
            layout_raw: DEFAULT_TEMPLATE.to_string(),
            conflict_policy: DEFAULT_CONFLICT_POLICY,
            delete_mode: DEFAULT_DELETE_MODE,
        }
    }
}

/// Work handed to the event loop for spawning on a background worker.
pub enum AppCommand {
    Scan {
        source: SourceCard,
        cancel: Arc<AtomicBool>,
    },
    Transfer {
        files: Vec<MediaFile>,
        options: PlanOptions,
        cancel: Arc<AtomicBool>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
}

impl Notice {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Info,
            text: text.into(),
        }
    }

    pub fn warning(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Warning,
            text: text.into(),
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            text: text.into(),
        }
    }
}

/// Small single-line text input with a character-based cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInput {
    pub value: String,
    pub cursor: usize,
}

impl TextInput {
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.chars().count();
        Self { value, cursor }
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.value
            .char_indices()
            .nth(char_index)
            .map(|(index, _)| index)
            .unwrap_or(self.value.len())
    }

    pub fn insert_char(&mut self, ch: char) {
        let index = self.byte_index(self.cursor);
        self.value.insert(index, ch);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = self.byte_index(self.cursor);
        let start = self.byte_index(self.cursor - 1);
        self.value.replace_range(start..end, "");
        self.cursor -= 1;
    }

    pub fn delete(&mut self) {
        let len = self.value.chars().count();
        if self.cursor >= len {
            return;
        }
        let start = self.byte_index(self.cursor);
        let end = self.byte_index(self.cursor + 1);
        self.value.replace_range(start..end, "");
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let len = self.value.chars().count();
        if self.cursor < len {
            self.cursor += 1;
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.value.chars().count();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutEditor {
    pub input: TextInput,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modal {
    Help,
    ConfirmTransfer,
    EditLayout(LayoutEditor),
    SourcePicker { index: usize },
    ConfirmCancelQuit,
}

#[derive(Debug, Clone, Default)]
pub struct CopyProgress {
    pub plan: Option<PlanSummary>,
    pub total_bytes: u64,
    pub bytes_done: u64,
    pub current_file: Option<String>,
    pub current_file_done: u64,
    pub current_file_total: u64,
    pub finished: Vec<FileResult>,
}

/// UI state for the whole application. All phase changes go through the
/// generated workflow transition table.
pub struct App {
    pub destination: PathBuf,
    pub layout_raw: String,
    pub layout: LayoutTemplate,
    pub conflict_policy: ConflictPolicy,
    pub delete_mode: DeleteMode,
    pub phase: Phase,
    pub modal: Option<Modal>,
    pub source: Option<SourceCard>,
    pub candidates: Vec<SourceCard>,
    pub files: Vec<MediaFile>,
    pub selected: Vec<bool>,
    pub table_state: TableState,
    pub notice: Option<Notice>,
    pub scan_found: usize,
    pub plan_summary: Option<PlanSummary>,
    pub progress: CopyProgress,
    pub summary: Option<ExecutionSummary>,
    pub error: Option<String>,
    pub should_quit: bool,
    pub quit_after_worker: bool,
    pub cancel_requested: bool,
    pub spinner_tick: usize,

    pending_scan_warnings: Vec<String>,
    commands: VecDeque<AppCommand>,
    active_cancel: Option<Arc<AtomicBool>>,
    discovery_override: Option<DiscoveryReport>,
}

impl App {
    pub fn new(config: AppConfig) -> Result<Self, String> {
        let layout = parse_template(&config.layout_raw).map_err(|err| err.to_string())?;
        Ok(Self {
            destination: config.destination,
            layout_raw: layout.raw.clone(),
            layout,
            conflict_policy: config.conflict_policy,
            delete_mode: config.delete_mode,
            phase: INITIAL_PHASE,
            modal: None,
            source: None,
            candidates: Vec::new(),
            files: Vec::new(),
            selected: Vec::new(),
            table_state: TableState::default(),
            notice: None,
            scan_found: 0,
            plan_summary: None,
            progress: CopyProgress::default(),
            summary: None,
            error: None,
            should_quit: false,
            quit_after_worker: false,
            cancel_requested: false,
            spinner_tick: 0,
            pending_scan_warnings: Vec::new(),
            commands: VecDeque::new(),
            active_cancel: None,
            discovery_override: None,
        })
    }

    fn discover(&self) -> DiscoveryReport {
        self.discovery_override
            .clone()
            .unwrap_or_else(discover_sources)
    }

    /// Discovers mounted cards and starts scanning or opens a source picker.
    pub fn bootstrap(&mut self) {
        if self.phase != Phase::Idle {
            return;
        }
        self.clear_notice();
        let report = self.discover();
        self.candidates = report.cards;
        self.pending_scan_warnings = report.warnings;
        self.choose_from_discovery_in_idle();
    }

    fn discover_and_start(&mut self) {
        self.clear_notice();
        let report = self.discover();
        self.candidates = report.cards;
        self.pending_scan_warnings = report.warnings;
        self.choose_from_discovery_in_idle();
    }

    fn choose_from_discovery_in_idle(&mut self) {
        match self.candidates.len() {
            0 => {
                let mut message =
                    "No mounted SD card with a DCIM folder found. Insert a card and press r."
                        .to_string();
                if !self.pending_scan_warnings.is_empty() {
                    message.push(' ');
                    message.push_str(&summarize_warnings(&self.pending_scan_warnings));
                }
                self.set_notice(Notice::error(message));
            }
            1 => {
                let source = self.candidates[0].clone();
                self.begin_scan_from_idle(source, PhaseEvent::ScanStarted);
            }
            _ => {
                self.modal = Some(Modal::SourcePicker { index: 0 });
                self.set_notice(Notice::info("Multiple cards found. Choose a source."));
            }
        }
    }

    /// Starts scanning a chosen source from the Idle phase.
    pub fn start_scan_from_idle(&mut self, source: SourceCard) {
        self.begin_scan_from_idle(source, PhaseEvent::ScanStarted);
    }

    fn begin_scan_from_idle(&mut self, source: SourceCard, event: PhaseEvent) {
        self.clear_notice();
        if !self.advance_phase(event) || self.phase != Phase::Scanning {
            return;
        }
        self.spawn_scan_work(source);
    }

    fn spawn_scan_work(&mut self, source: SourceCard) {
        self.source = Some(source.clone());
        self.files.clear();
        self.selected.clear();
        self.table_state = TableState::default();
        self.plan_summary = None;
        self.progress = CopyProgress::default();
        self.summary = None;
        self.error = None;
        self.notice = None;
        self.scan_found = 0;
        self.cancel_requested = false;
        self.quit_after_worker = false;

        let cancel = Arc::new(AtomicBool::new(false));
        self.active_cancel = Some(cancel.clone());
        self.commands.push_back(AppCommand::Scan { source, cancel });
    }

    fn rescan(&mut self) {
        if !matches!(self.phase, Phase::Review | Phase::Completed | Phase::Failed) {
            return;
        }
        self.clear_notice();
        if !self.advance_phase(PhaseEvent::RescanStarted) || self.phase != Phase::Scanning {
            return;
        }

        let report = self.discover();
        self.candidates = report.cards;
        self.pending_scan_warnings = report.warnings;
        match self.candidates.len() {
            0 => {
                let mut message =
                    "No mounted SD card with a DCIM folder found. Insert a card and press r."
                        .to_string();
                if !self.pending_scan_warnings.is_empty() {
                    message.push(' ');
                    message.push_str(&summarize_warnings(&self.pending_scan_warnings));
                }
                self.fail_scan(message);
            }
            1 => {
                let source = self.candidates[0].clone();
                self.spawn_scan_work(source);
            }
            _ => {
                if self.advance_phase(PhaseEvent::SourceChoiceRequired) {
                    self.modal = Some(Modal::SourcePicker { index: 0 });
                    self.set_notice(Notice::info("Multiple cards found. Choose a source."));
                }
            }
        }
    }

    fn fail_scan(&mut self, error: String) {
        self.active_cancel = None;
        self.pending_scan_warnings.clear();
        self.advance_phase(PhaseEvent::ScanFailed);
        self.error = Some(error);
        self.close_stale_quit_modal();
        if self.quit_after_worker {
            self.should_quit = true;
        }
    }

    fn close_stale_quit_modal(&mut self) {
        if !self.quit_after_worker && self.modal == Some(Modal::ConfirmCancelQuit) {
            self.modal = None;
        }
    }

    fn request_transfer(&mut self) {
        if self.phase != Phase::Review {
            return;
        }
        if self.selected_count() == 0 {
            self.set_notice(Notice::warning(
                "Select at least one file first (Space toggles a file, 'a' selects all).",
            ));
            return;
        }
        self.modal = Some(Modal::ConfirmTransfer);
    }

    fn start_transfer(&mut self) {
        let files = self.collect_selected_files();
        if files.is_empty() {
            return;
        }
        self.clear_notice();
        if !self.advance_phase(PhaseEvent::TransferConfirmed) {
            return;
        }

        self.plan_summary = None;
        self.progress = CopyProgress::default();
        self.summary = None;
        self.error = None;
        self.cancel_requested = false;
        self.quit_after_worker = false;

        let options = PlanOptions {
            destination_root: self.destination.clone(),
            template: self.layout.clone(),
            conflict_policy: self.conflict_policy,
            delete_mode: self.delete_mode,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_cancel = Some(cancel.clone());
        self.commands.push_back(AppCommand::Transfer {
            files,
            options,
            cancel,
        });
    }

    fn request_quit(&mut self) {
        if matches!(self.phase, Phase::Scanning | Phase::Planning | Phase::Copying) {
            self.modal = Some(Modal::ConfirmCancelQuit);
        } else {
            self.should_quit = true;
        }
    }

    fn confirm_cancel_and_quit(&mut self) {
        if let Some(cancel) = &self.active_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.quit_after_worker = true;
        self.cancel_requested = true;
        self.set_notice(Notice::info(
            "Cancelling and waiting for the worker to stop...",
        ));
    }

    fn request_cancel_transfer(&mut self) {
        if matches!(self.phase, Phase::Planning | Phase::Copying) && !self.cancel_requested {
            if let Some(cancel) = &self.active_cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            self.cancel_requested = true;
            self.set_notice(Notice::info(
                "Cancelling transfer; the current temporary file will be removed...",
            ));
        }
    }

    fn dismiss_result(&mut self) {
        if !matches!(self.phase, Phase::Completed | Phase::Failed) {
            return;
        }
        let previous_error = self.error.take();
        if !self.advance_phase(PhaseEvent::ResultDismissed) {
            return;
        }
        match previous_error {
            Some(error) => self.set_notice(Notice::warning(format!(
                "Last attempt failed: {error}"
            ))),
            None => self.notice = None,
        }
    }

    fn open_layout_editor(&mut self) {
        self.modal = Some(Modal::EditLayout(LayoutEditor {
            input: TextInput::new(self.layout_raw.clone()),
            error: None,
        }));
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.request_quit();
            return;
        }

        if let Some(modal) = self.modal.take() {
            self.modal = self.handle_modal_key(modal, key);
            return;
        }

        match self.phase {
            Phase::Idle => self.handle_idle_key(key),
            Phase::Scanning | Phase::Planning | Phase::Copying => self.handle_worker_phase_key(key),
            Phase::Review => self.handle_review_key(key),
            Phase::Completed | Phase::Failed => self.handle_result_key(key),
        }
    }

    fn handle_modal_key(&mut self, modal: Modal, key: KeyEvent) -> Option<Modal> {
        match modal {
            Modal::Help => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Enter => None,
                _ => Some(Modal::Help),
            },
            Modal::ConfirmTransfer => match key.code {
                KeyCode::Enter | KeyCode::Char('y') => {
                    self.start_transfer();
                    None
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => None,
                _ => Some(Modal::ConfirmTransfer),
            },
            Modal::ConfirmCancelQuit => match key.code {
                KeyCode::Enter | KeyCode::Char('y') => {
                    self.confirm_cancel_and_quit();
                    None
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => None,
                _ => Some(Modal::ConfirmCancelQuit),
            },
            Modal::SourcePicker { mut index } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.set_notice(Notice::info(
                        "Source selection cancelled. Press r to scan again.",
                    ));
                    None
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    index = index.saturating_sub(1);
                    Some(Modal::SourcePicker { index })
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if index + 1 < self.candidates.len() {
                        index += 1;
                    }
                    Some(Modal::SourcePicker { index })
                }
                KeyCode::Enter => {
                    if let Some(source) = self.candidates.get(index).cloned() {
                        self.begin_scan_from_idle(source, PhaseEvent::SourceChosen);
                    }
                    None
                }
                _ => Some(Modal::SourcePicker { index }),
            },
            Modal::EditLayout(mut editor) => match key.code {
                KeyCode::Esc => None,
                KeyCode::Enter => match parse_template(&editor.input.value) {
                    Ok(template) => {
                        self.layout_raw = template.raw.clone();
                        self.layout = template;
                        self.set_notice(Notice::info(
                            "Layout updated; previews use the new template.",
                        ));
                        None
                    }
                    Err(err) => {
                        editor.error = Some(err.to_string());
                        Some(Modal::EditLayout(editor))
                    }
                },
                KeyCode::Char(ch) => {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        || key.modifiers.contains(KeyModifiers::ALT)
                    {
                        return Some(Modal::EditLayout(editor));
                    }
                    if !ch.is_control() {
                        editor.input.insert_char(ch);
                        editor.error = None;
                    }
                    Some(Modal::EditLayout(editor))
                }
                KeyCode::Backspace => {
                    editor.input.backspace();
                    editor.error = None;
                    Some(Modal::EditLayout(editor))
                }
                KeyCode::Delete => {
                    editor.input.delete();
                    editor.error = None;
                    Some(Modal::EditLayout(editor))
                }
                KeyCode::Left => {
                    editor.input.move_left();
                    Some(Modal::EditLayout(editor))
                }
                KeyCode::Right => {
                    editor.input.move_right();
                    Some(Modal::EditLayout(editor))
                }
                KeyCode::Home => {
                    editor.input.home();
                    Some(Modal::EditLayout(editor))
                }
                KeyCode::End => {
                    editor.input.end();
                    Some(Modal::EditLayout(editor))
                }
                _ => Some(Modal::EditLayout(editor)),
            },
        }
    }

    fn handle_idle_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('r') => self.discover_and_start(),
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            _ => {}
        }
    }

    fn handle_worker_phase_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Esc if matches!(self.phase, Phase::Planning | Phase::Copying) => {
                self.request_cancel_transfer()
            }
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            _ => {}
        }
    }

    fn handle_review_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('j') | KeyCode::Down => self.move_row(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_row(-1),
            KeyCode::PageDown => self.move_row(10),
            KeyCode::PageUp => self.move_row(-10),
            KeyCode::Home => self.move_home(),
            KeyCode::End => self.move_end(),
            KeyCode::Char(' ') => self.toggle_current(),
            KeyCode::Char('a') => self.toggle_all(),
            KeyCode::Char('e') => self.open_layout_editor(),
            KeyCode::Char('c') => {
                self.conflict_policy = self.conflict_policy.next();
                self.set_notice(Notice::info(format!(
                    "Conflict policy: {}.",
                    self.conflict_policy.label()
                )));
            }
            KeyCode::Char('d') => {
                self.delete_mode = self.delete_mode.next();
                if self.delete_mode == DeleteMode::DeleteAfterVerify {
                    self.set_notice(Notice::warning(
                        "Delete after verify ON: sources are removed only after verification.",
                    ));
                } else {
                    self.set_notice(Notice::info(
                        "Card kept intact: source files will not be deleted.",
                    ));
                }
            }
            KeyCode::Enter | KeyCode::Char('t') => self.request_transfer(),
            KeyCode::Char('r') => self.rescan(),
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            _ => {}
        }
    }

    fn handle_result_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('r') => self.rescan(),
            KeyCode::Esc | KeyCode::Enter => self.dismiss_result(),
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            _ => {}
        }
    }

    /// Handles an event from a scan or transfer worker.
    pub fn handle_worker_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::ScanProgress { found } => {
                if self.phase == Phase::Scanning {
                    self.scan_found = found;
                }
            }
            WorkerEvent::ScanSucceeded {
                source,
                files,
                warnings,
            } => self.on_scan_succeeded(source, files, warnings),
            WorkerEvent::ScanFailed { error } => {
                if self.phase == Phase::Scanning {
                    self.fail_scan(error);
                }
            }
            WorkerEvent::PlanPrepared { summary } => {
                if self.phase == Phase::Planning {
                    self.advance_phase(PhaseEvent::PlanReady);
                    self.plan_summary = Some(summary);
                    self.progress = CopyProgress {
                        plan: Some(summary),
                        total_bytes: summary.bytes_to_copy,
                        ..CopyProgress::default()
                    };
                }
            }
            WorkerEvent::PlanFailed { error } => {
                if self.phase == Phase::Planning {
                    self.active_cancel = None;
                    self.cancel_requested = false;
                    self.advance_phase(PhaseEvent::TransferFailed);
                    self.error = Some(error);
                    self.close_stale_quit_modal();
                    if self.quit_after_worker {
                        self.should_quit = true;
                    }
                }
            }
            WorkerEvent::TransferEvent(event) => self.on_transfer_event(event),
            WorkerEvent::TransferFinished { summary } => self.on_transfer_finished(summary),
            WorkerEvent::TransferCancelled => {
                if self.phase == Phase::Planning {
                    self.active_cancel = None;
                    self.cancel_requested = false;
                    self.advance_phase(PhaseEvent::TransferCancelled);
                    self.set_notice(Notice::warning(
                        "Transfer cancelled before copying started.",
                    ));
                    self.close_stale_quit_modal();
                    if self.quit_after_worker {
                        self.should_quit = true;
                    }
                }
            }
        }
    }

    fn on_scan_succeeded(
        &mut self,
        source: SourceCard,
        files: Vec<MediaFile>,
        warnings: Vec<String>,
    ) {
        if self.phase != Phase::Scanning {
            return;
        }
        self.active_cancel = None;
        self.cancel_requested = false;
        self.advance_phase(PhaseEvent::ScanSucceeded);
        self.source = Some(source);
        self.scan_found = files.len();
        let count = files.len();
        self.files = files;
        if self.files.is_empty() {
            self.selected.clear();
            self.table_state = TableState::default();
        } else {
            self.selected = vec![true; self.files.len()];
            self.table_state = TableState::default();
            self.table_state.select(Some(0));
        }

        let mut all_warnings = std::mem::take(&mut self.pending_scan_warnings);
        all_warnings.extend(warnings);
        if count == 0 {
            let mut text = "No supported images found in DCIM. Press r to rescan.".to_string();
            if !all_warnings.is_empty() {
                text.push(' ');
                text.push_str(&summarize_warnings(&all_warnings));
            }
            self.set_notice(Notice::error(text));
        } else if !all_warnings.is_empty() {
            self.set_notice(Notice::warning(summarize_warnings(&all_warnings)));
        } else {
            self.notice = None;
        }

        self.close_stale_quit_modal();
        if self.quit_after_worker {
            self.should_quit = true;
        }
    }

    fn on_transfer_event(&mut self, event: ExecutionEvent) {
        match event {
            ExecutionEvent::FileStarted {
                file_name,
                file_bytes,
                ..
            } => {
                self.progress.current_file = Some(file_name);
                self.progress.current_file_done = 0;
                self.progress.current_file_total = file_bytes;
            }
            ExecutionEvent::Progress {
                file_done,
                total_done,
                total_bytes,
                ..
            } => {
                self.progress.current_file_done = file_done;
                self.progress.bytes_done = total_done;
                self.progress.total_bytes = total_bytes;
            }
            ExecutionEvent::FileFinished(result) => {
                self.progress.current_file = None;
                self.progress.current_file_done = 0;
                self.progress.current_file_total = 0;
                self.progress.finished.push(result);
            }
        }
    }

    fn on_transfer_finished(&mut self, summary: ExecutionSummary) {
        if self.phase != Phase::Copying {
            return;
        }
        self.active_cancel = None;
        self.cancel_requested = false;

        if summary.cancelled {
            let copied = summary.copied;
            let completed = summary.results.len();
            let total = summary.total_items;
            self.advance_phase(PhaseEvent::TransferCancelled);
            self.set_notice(Notice::warning(format!(
                "Cancelled: {copied} copied, {completed}/{total} processed. Re-run to continue."
            )));
        } else {
            self.progress.current_file = None;
            self.progress.bytes_done = self.progress.total_bytes;
            self.advance_phase(PhaseEvent::TransferCompleted);
            self.summary = Some(summary);
        }

        self.close_stale_quit_modal();
        if self.quit_after_worker {
            self.should_quit = true;
        }
    }

    fn advance_phase(&mut self, event: PhaseEvent) -> bool {
        match advance(self.phase, event) {
            Ok(next) => {
                self.phase = next;
                true
            }
            Err(err) => {
                self.set_notice(Notice::error(format!("Internal workflow error: {err}")));
                false
            }
        }
    }

    /// Draws all commands queued since the last call.
    pub fn take_commands(&mut self) -> Vec<AppCommand> {
        self.commands.drain(..).collect()
    }

    pub fn tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
    }

    pub fn selected_count(&self) -> usize {
        self.selected.iter().filter(|selected| **selected).count()
    }

    pub fn selected_bytes(&self) -> u64 {
        self.files
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(file, _)| file.size)
            .sum()
    }

    pub fn all_selected(&self) -> bool {
        !self.selected.is_empty() && self.selected.iter().all(|selected| *selected)
    }

    pub fn preview_for(&self, file: &MediaFile) -> String {
        preview_relative_path(&self.layout, file)
            .display()
            .to_string()
    }

    pub fn folder_for(&self, file: &MediaFile) -> String {
        render_for(&self.layout, &file.camera, file.capture_date)
            .display()
            .to_string()
    }

    fn collect_selected_files(&self) -> Vec<MediaFile> {
        self.files
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(file, _)| file.clone())
            .collect()
    }

    fn current_row(&self) -> Option<usize> {
        self.table_state.selected().filter(|row| *row < self.files.len())
    }

    fn move_row(&mut self, delta: isize) {
        if self.files.is_empty() {
            return;
        }
        let last = self.files.len() as isize - 1;
        let current = self
            .table_state
            .selected()
            .map(|row| row as isize)
            .unwrap_or(0);
        let next = (current + delta).clamp(0, last) as usize;
        self.table_state.select(Some(next));
    }

    fn move_home(&mut self) {
        if !self.files.is_empty() {
            self.table_state.select(Some(0));
        }
    }

    fn move_end(&mut self) {
        if !self.files.is_empty() {
            self.table_state.select(Some(self.files.len() - 1));
        }
    }

    fn toggle_current(&mut self) {
        if let Some(row) = self.current_row()
            && let Some(selected) = self.selected.get_mut(row)
        {
            *selected = !*selected;
        }
    }

    fn toggle_all(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        let target = !self.all_selected();
        self.selected.fill(target);
    }

    fn set_notice(&mut self, notice: Notice) {
        self.notice = Some(notice);
    }

    fn clear_notice(&mut self) {
        self.notice = None;
    }
}

fn summarize_warnings(warnings: &[String]) -> String {
    match warnings {
        [] => String::new(),
        [single] => format!("Scan warning: {single}"),
        [first, rest @ ..] => format!("Scan warning ({} total): {first} (+{} more)", warnings.len(), rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::CaptureDate;
    use crate::generated::catalog::MediaKind;
    use crate::plan::ActionKind;
    use crate::transfer::FileStatus;
    use crossterm::event::KeyEvent;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    fn test_app(destination: &std::path::Path) -> App {
        let mut app = App::new(AppConfig {
            destination: destination.to_path_buf(),
            layout_raw: "{camera}/{year}/{date}".into(),
            conflict_policy: ConflictPolicy::SkipIdentical,
            delete_mode: DeleteMode::Keep,
        })
        .unwrap();
        app.discovery_override = Some(DiscoveryReport {
            cards: vec![card()],
            warnings: Vec::new(),
        });
        app
    }

    fn card() -> SourceCard {
        SourceCard {
            root: PathBuf::from("/run/media/snorre/CARD"),
            dcim: PathBuf::from("/run/media/snorre/CARD/DCIM"),
            name: "CARD".into(),
            removable: true,
        }
    }

    fn dummy_file(index: usize) -> MediaFile {
        MediaFile {
            source_path: PathBuf::from(format!("/run/media/snorre/CARD/DCIM/100MSDCF/DSC0000{index}.JPG")),
            relative_source: PathBuf::from(format!("DCIM/100MSDCF/DSC0000{index}.JPG")),
            file_name: format!("DSC0000{index}.JPG"),
            size: 100 * index as u64,
            modified: UNIX_EPOCH + Duration::from_secs(1_780_000_000),
            kind: MediaKind::Jpeg,
            camera: "SONY ILCE-7C".into(),
            capture_date: CaptureDate::new(2026, 12, 17).unwrap(),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(code), KeyModifiers::CONTROL)
    }

    fn scan_to_review(app: &mut App, files: Vec<MediaFile>) {
        app.start_scan_from_idle(card());
        app.take_commands();
        app.handle_worker_event(WorkerEvent::ScanSucceeded {
            source: card(),
            files,
            warnings: Vec::new(),
        });
    }

    fn working_summary() -> (PlanSummary, ExecutionSummary) {
        let plan = PlanSummary {
            total: 2,
            copy_count: 2,
            bytes_to_copy: 300,
            ..PlanSummary::default()
        };
        let summary = ExecutionSummary {
            total_items: 2,
            copied: 2,
            bytes_copied: 300,
            ..ExecutionSummary::default()
        };
        (plan, summary)
    }

    #[test]
    fn full_happy_path_uses_generated_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(&dir.path().join("Pictures"));
        assert_eq!(app.phase, Phase::Idle);

        app.start_scan_from_idle(card());
        assert_eq!(app.phase, Phase::Scanning);
        let cmds = app.take_commands();
        assert!(matches!(&cmds[0], AppCommand::Scan { source, .. } if source.name == "CARD"));

        app.handle_worker_event(WorkerEvent::ScanSucceeded {
            source: card(),
            files: vec![dummy_file(1), dummy_file(2)],
            warnings: Vec::new(),
        });
        assert_eq!(app.phase, Phase::Review);
        assert_eq!(app.selected_count(), 2);
        assert!(app.all_selected());

        app.handle_key(key(KeyCode::Char('t')));
        assert!(matches!(app.modal, Some(Modal::ConfirmTransfer)));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.phase, Phase::Planning);
        assert_eq!(app.modal, None);
        let cmds = app.take_commands();
        assert!(matches!(&cmds[0], AppCommand::Transfer { files, options, .. } if files.len() == 2 && options.conflict_policy == ConflictPolicy::SkipIdentical));
        assert_eq!(cmds.len(), 1);

        let (plan, summary) = working_summary();
        app.handle_worker_event(WorkerEvent::PlanPrepared { summary: plan });
        assert_eq!(app.phase, Phase::Copying);
        app.handle_worker_event(WorkerEvent::TransferEvent(ExecutionEvent::FileStarted {
            index: 0,
            total: 2,
            file_name: "DSC00001.JPG".into(),
            file_bytes: 100,
        }));
        app.handle_worker_event(WorkerEvent::TransferEvent(ExecutionEvent::Progress {
            index: 0,
            file_done: 50,
            total_done: 50,
            total_bytes: 300,
        }));
        assert_eq!(app.progress.bytes_done, 50);
        assert_eq!(app.progress.current_file.as_deref(), Some("DSC00001.JPG"));

        app.handle_worker_event(WorkerEvent::TransferFinished { summary });
        assert_eq!(app.phase, Phase::Completed);
        assert!(app.summary.is_some());

        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.phase, Phase::Review);

        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.phase, Phase::Scanning);
        assert!(matches!(app.take_commands().as_slice(), [AppCommand::Scan { .. }]));
    }

    #[test]
    fn selection_navigation_and_toggles() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1), dummy_file(2), dummy_file(3)]);

        assert_eq!(app.table_state.selected(), Some(0));
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(app.table_state.selected(), Some(1));
        app.handle_key(key(KeyCode::Char(' ')));
        assert_eq!(app.selected_count(), 2);
        assert_eq!(app.selected_bytes(), 400);
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(app.selected_count(), 3);
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(app.selected_count(), 0);
        assert!(!app.all_selected());

        app.handle_key(key(KeyCode::Enter));
        assert!(app.modal.is_none());
        assert!(app.notice.as_ref().is_some_and(|n| n.kind == NoticeKind::Warning));

        app.handle_key(key(KeyCode::End));
        assert_eq!(app.table_state.selected(), Some(2));
        app.handle_key(key(KeyCode::Home));
        assert_eq!(app.table_state.selected(), Some(0));
    }

    #[test]
    fn layout_editor_rejects_invalid_and_applies_valid_templates() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1)]);

        app.handle_key(key(KeyCode::Char('e')));
        let Some(Modal::EditLayout(mut editor)) = app.modal.take() else {
            panic!("expected layout editor");
        };
        editor.input = TextInput::new("{camera}/../{date}");
        app.modal = Some(Modal::EditLayout(editor));
        app.handle_key(key(KeyCode::Enter));
        match &app.modal {
            Some(Modal::EditLayout(editor)) => {
                assert!(editor.error.as_deref().is_some_and(|e| e.contains("not a safe relative name")));
            }
            other => panic!("expected editor to stay open, got {other:?}"),
        }
        assert_eq!(app.layout_raw, "{camera}/{year}/{date}");

        let Some(Modal::EditLayout(editor)) = app.modal.take() else {
            panic!("expected layout editor to remain open");
        };
        app.modal = Some(Modal::EditLayout(LayoutEditor {
            input: TextInput::new("{camera}/{year}/{date}/a"),
            error: editor.error,
        }));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.modal.is_none());
        assert_eq!(app.layout_raw, "{camera}/{year}/{date}/a");

        // Backspace removes the trailing literal.
        app.handle_key(key(KeyCode::Char('e')));
        app.handle_key(key(KeyCode::Backspace));
        app.handle_key(key(KeyCode::Backspace));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.modal.is_none());
        assert_eq!(app.layout_raw, "{camera}/{year}/{date}");
        assert_eq!(app.preview_for(&dummy_file(1)), "SONY_ILCE-7C/2026/2026-12-17/DSC00001.JPG");
    }

    #[test]
    fn policy_controls_cycle_generated_values() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, Vec::new());
        assert_eq!(app.conflict_policy, ConflictPolicy::SkipIdentical);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.conflict_policy, ConflictPolicy::Rename);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.conflict_policy, ConflictPolicy::Skip);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.conflict_policy, ConflictPolicy::SkipIdentical);

        assert_eq!(app.delete_mode, DeleteMode::Keep);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.delete_mode, DeleteMode::DeleteAfterVerify);
        assert!(app.notice.as_ref().is_some_and(|n| n.kind == NoticeKind::Warning));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.delete_mode, DeleteMode::Keep);
    }

    #[test]
    fn cancelling_a_transfer_returns_to_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1)]);
        app.handle_key(key(KeyCode::Char('t')));
        app.handle_key(key(KeyCode::Enter));
        let cmds = app.take_commands();
        let AppCommand::Transfer { cancel, .. } = &cmds[0] else {
            panic!("expected transfer command");
        };
        let cancel = cancel.clone();
        let (plan, _) = working_summary();
        app.handle_worker_event(WorkerEvent::PlanPrepared { summary: plan });
        assert_eq!(app.phase, Phase::Copying);

        app.handle_key(key(KeyCode::Esc));
        assert!(app.cancel_requested);
        assert!(cancel.load(Ordering::Relaxed));

        let mut summary = working_summary().1;
        summary.cancelled = true;
        summary.copied = 1;
        summary.results.push(FileResult {
            index: 0,
            file_name: "DSC00001.JPG".into(),
            status: FileStatus::Copied {
                renamed: false,
                source_deleted: false,
                delete_error: None,
            },
        });
        app.handle_worker_event(WorkerEvent::TransferFinished { summary });
        assert_eq!(app.phase, Phase::Review);
        assert!(app.notice.as_ref().is_some_and(|n| n.text.contains("Cancelled")));
        assert!(!app.should_quit);
    }

    #[test]
    fn quitting_during_copy_waits_for_cancelled_worker() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1)]);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Enter));
        let cmds = app.take_commands();
        let AppCommand::Transfer { cancel, .. } = &cmds[0] else {
            panic!("expected transfer command");
        };
        let cancel = cancel.clone();
        app.handle_worker_event(WorkerEvent::PlanPrepared {
            summary: working_summary().0,
        });

        app.handle_key(key(KeyCode::Char('q')));
        assert!(matches!(app.modal, Some(Modal::ConfirmCancelQuit)));
        assert!(!app.should_quit);
        app.handle_key(key(KeyCode::Enter));
        assert!(app.quit_after_worker);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(!app.should_quit);
        assert!(app.modal.is_none());

        let mut summary = working_summary().1;
        summary.cancelled = true;
        app.handle_worker_event(WorkerEvent::TransferFinished { summary });
        assert!(app.should_quit);
        assert_eq!(app.phase, Phase::Review);
    }

    #[test]
    fn source_picker_selects_a_card_and_starts_scanning() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let second = SourceCard {
            root: PathBuf::from("/Volumes/SECOND"),
            dcim: PathBuf::from("/Volumes/SECOND/DCIM"),
            name: "SECOND".into(),
            removable: true,
        };
        app.candidates = vec![card(), second];
        app.modal = Some(Modal::SourcePicker { index: 0 });
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(app.phase, Phase::Scanning);
        assert!(app.modal.is_none());
        assert_eq!(app.source.as_ref().unwrap().name, "SECOND");
        let cmds = app.take_commands();
        assert!(matches!(&cmds[0], AppCommand::Scan { source, .. } if source.name == "SECOND"));
    }

    #[test]
    fn bootstrap_handles_zero_one_and_multiple_cards() {
        let dir = tempfile::tempdir().unwrap();

        let mut empty = test_app(dir.path());
        empty.discovery_override = Some(DiscoveryReport::default());
        empty.bootstrap();
        assert_eq!(empty.phase, Phase::Idle);
        assert!(empty.notice.as_ref().is_some_and(|n| n.kind == NoticeKind::Error && n.text.contains("No mounted SD card")));
        assert!(empty.take_commands().is_empty());

        let mut single = test_app(dir.path());
        single.bootstrap();
        assert_eq!(single.phase, Phase::Scanning);
        assert_eq!(single.source.as_ref().unwrap().name, "CARD");
        assert!(matches!(single.take_commands().as_slice(), [AppCommand::Scan { .. }]));

        let mut multiple = test_app(dir.path());
        let second = SourceCard {
            root: PathBuf::from("/Volumes/SECOND"),
            dcim: PathBuf::from("/Volumes/SECOND/DCIM"),
            name: "SECOND".into(),
            removable: true,
        };
        multiple.discovery_override = Some(DiscoveryReport {
            cards: vec![card(), second],
            warnings: Vec::new(),
        });
        multiple.bootstrap();
        assert_eq!(multiple.phase, Phase::Idle);
        assert!(matches!(multiple.modal, Some(Modal::SourcePicker { index: 0 })));
        assert!(multiple.take_commands().is_empty());
        multiple.handle_key(key(KeyCode::Enter));
        assert_eq!(multiple.phase, Phase::Scanning);
        assert_eq!(multiple.source.as_ref().unwrap().name, "CARD");
    }

    #[test]
    fn rescan_without_a_card_moves_to_failed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1)]);
        app.discovery_override = Some(DiscoveryReport::default());
        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.phase, Phase::Failed);
        assert!(app.error.as_deref().is_some_and(|e| e.contains("No mounted SD card")));
    }

    #[test]
    fn plan_failure_moves_to_failed_and_dismiss_returns_to_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1)]);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Enter));
        app.take_commands();
        app.handle_worker_event(WorkerEvent::PlanFailed {
            error: "not enough free space".into(),
        });
        assert_eq!(app.phase, Phase::Failed);
        assert_eq!(app.error.as_deref(), Some("not enough free space"));

        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.phase, Phase::Review);
        assert!(app.notice.as_ref().is_some_and(|n| n.text.contains("not enough free space")));
        assert!(app.error.is_none());
    }

    #[test]
    fn transfer_cancel_before_planning_returns_to_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        scan_to_review(&mut app, vec![dummy_file(1)]);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Enter));
        app.take_commands();
        app.handle_worker_event(WorkerEvent::TransferCancelled);
        assert_eq!(app.phase, Phase::Review);
        assert!(app.notice.as_ref().is_some_and(|n| n.text.contains("cancelled")));
    }

    #[test]
    fn ctrl_c_quits_only_in_stable_phases() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.handle_key(ctrl('c'));
        assert!(app.should_quit);
    }

    #[test]
    fn text_input_handles_unicode_and_editing() {
        let mut input = TextInput::new("aøb");
        input.move_left();
        input.insert_char('æ');
        assert_eq!(input.value, "aøæb");
        input.backspace();
        assert_eq!(input.value, "aøb");
        input.delete();
        assert_eq!(input.value, "aø");
        input.home();
        input.insert_char('X');
        assert_eq!(input.value, "Xaø");
        input.end();
        assert_eq!(input.cursor, 3);
    }

    #[test]
    fn action_labels_are_stable() {
        assert_eq!(ActionKind::Copy.label(), "Copy");
        assert_eq!(ActionKind::CopyRenamed.label(), "Copy (renamed)");
    }
}
