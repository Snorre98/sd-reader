use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Gauge, Paragraph, Row, Table, Wrap};

use crate::app::{App, LayoutEditor, Modal, NoticeKind, TextInput};
use crate::config::display_path;
use crate::generated::policies::DeleteMode;
use crate::generated::workflow::Phase;
use crate::layout::{parse_template, preview_relative_path, preview_with_sample};
use crate::transfer::{FileResult, FileStatus, human_bytes};

const MIN_WIDTH: u16 = 72;
const MIN_HEIGHT: u16 = 20;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Draws the complete interface for the current application state.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let message = format!(
            "Terminal too small\nNeed at least {MIN_WIDTH}x{MIN_HEIGHT}, current {}x{}",
            area.width, area.height
        );
        let paragraph = Paragraph::new(message)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true });
        frame.render_widget(paragraph, area);
        return;
    }

    let settings_height = if app.phase == Phase::Review { 6 } else { 0 };
    let [header_area, body_area, settings_area, notice_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(settings_height),
        Constraint::Length(1),
        Constraint::Length(2),
    ])
    .areas(area);

    render_header(frame, app, header_area);
    match app.phase {
        Phase::Idle => render_idle(frame, app, body_area),
        Phase::Scanning => render_scanning(frame, app, body_area),
        Phase::Review => render_review(frame, app, body_area),
        Phase::Planning => render_planning(frame, app, body_area),
        Phase::Copying => render_copying(frame, app, body_area),
        Phase::Completed => render_completed(frame, app, body_area),
        Phase::Failed => render_failed(frame, app, body_area),
    }
    if settings_height > 0 {
        render_settings(frame, app, settings_area);
    }
    render_notice(frame, app, notice_area);
    render_footer(frame, app, footer_area);
    render_modal(frame, app, area);
}

fn phase_color(phase: Phase) -> Color {
    match phase {
        Phase::Idle => Color::Gray,
        Phase::Scanning => Color::Cyan,
        Phase::Review => Color::Green,
        Phase::Planning => Color::Yellow,
        Phase::Copying => Color::Yellow,
        Phase::Completed => Color::Green,
        Phase::Failed => Color::Red,
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![
        Span::styled(
            " sd-reader ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            app.phase.label(),
            Style::default()
                .fg(phase_color(app.phase))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  │  ", Style::default().fg(Color::DarkGray)),
        Span::styled("card ", Style::default().fg(Color::DarkGray)),
    ];

    let source_name = app
        .source
        .as_ref()
        .map(|source| source.name.clone())
        .unwrap_or_else(|| "not selected".to_string());
    spans.push(Span::styled(source_name, Style::default().add_modifier(Modifier::BOLD)));
    spans.push(Span::styled("  →  ", Style::default().fg(Color::DarkGray)));
    spans.push(Span::styled("dest ", Style::default().fg(Color::DarkGray)));
    spans.push(Span::raw(display_path(&app.destination)));

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_idle(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered()
        .title(" Ready ")
        .border_style(Style::default().fg(Color::Cyan));
    let lines = vec![
        Line::from(Span::styled(
            "Copy photos from a mounted SD card into your Pictures folder.",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from("Insert a card containing a DCIM folder (desktop automount must be active)."),
        Line::from(format!(
            "Default destination: {}",
            display_path(&app.destination)
        )),
        Line::from("Press r to scan, or start with --source PATH to choose a card directly."),
        Line::from("Press ? for keys and safety notes."),
    ];
    let paragraph = Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block);
    frame.render_widget(paragraph, area);
}

fn render_scanning(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered()
        .title(" Scanning card ")
        .border_style(Style::default().fg(Color::Cyan));
    let source = app
        .source
        .as_ref()
        .map(|source| source.display_name())
        .unwrap_or_else(|| "card".to_string());
    let spinner = SPINNER[app.spinner_tick % SPINNER.len()];
    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!("{spinner} "),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Reading supported images and EXIF metadata from DCIM",
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from(source),
        Line::from(format!("{} supported image(s) found so far", app.scan_found)),
        Line::from("Files without usable EXIF metadata fall back to file date and Unknown Camera."),
    ];
    let paragraph = Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block);
    frame.render_widget(paragraph, area);
}

fn render_planning(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered()
        .title(" Planning transfer ")
        .border_style(Style::default().fg(Color::Yellow));
    let spinner = SPINNER[app.spinner_tick % SPINNER.len()];
    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!("{spinner} "),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Comparing selected files with the destination",
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from(format!(
            "Selected  {} file(s), {}",
            app.selected_count(),
            human_bytes(app.selected_bytes())
        )),
        Line::from(format!("Destination  {}", display_path(&app.destination))),
        Line::from(format!("Layout  {}", app.layout_raw)),
        Line::from(format!(
            "Conflicts  {}   |   Delete mode  {}",
            app.conflict_policy.label(),
            app.delete_mode.label()
        )),
        Line::from("Checking duplicates, name collisions and free space..."),
    ];
    let paragraph = Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block);
    frame.render_widget(paragraph, area);
}

fn render_review(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::bordered()
        .title(format!(
            " Files  {}/{} selected  |  {} ",
            app.selected_count(),
            app.files.len(),
            human_bytes(app.selected_bytes())
        ))
        .border_style(Style::default().fg(Color::Cyan));

    if app.files.is_empty() {
        let paragraph = Paragraph::new(vec![
            Line::from("No supported images on this card."),
            Line::from("Insert a card with photos inside DCIM, then press r to rescan.")
                .style(Style::default().fg(Color::DarkGray)),
        ])
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block);
        frame.render_widget(paragraph, area);
        return;
    }

    let rows: Vec<Row> = app
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let selected = app.selected.get(index).copied().unwrap_or(false);
            let marker = if selected { "[x]" } else { "[ ]" };
            let style = if selected {
                Style::default()
            } else {
                Style::default().fg(Color::DarkGray)
            };
            Row::new(vec![
                Cell::from(marker),
                Cell::from(file.file_name.clone()),
                Cell::from(file.capture_date.to_string()),
                Cell::from(file.camera.clone()),
                Cell::from(app.folder_for(file)),
            ])
            .style(style)
        })
        .collect();

    let header = Row::new(vec!["Sel", "File", "Date", "Camera", "Folder"])
        .style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );

    let table = Table::new(
        rows,
        [
            Constraint::Length(3),
            Constraint::Fill(2),
            Constraint::Length(10),
            Constraint::Length(14),
            Constraint::Fill(3),
        ],
    )
    .header(header)
    .block(block)
    .column_spacing(1)
    .highlight_symbol("›")
    .row_highlight_style(
        Style::default()
            .bg(Color::Blue)
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    );

    frame.render_stateful_widget(table, area, &mut app.table_state);
}

fn render_settings(frame: &mut Frame, app: &App, area: Rect) {
    let label = Style::default().fg(Color::DarkGray);
    let key = Style::default().fg(Color::Cyan);
    let delete_style = if app.delete_mode == DeleteMode::DeleteAfterVerify {
        Style::default()
            .fg(Color::Red)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Green)
    };

    let lines = vec![
        Line::from(vec![
            Span::styled(" Destination  ", label),
            Span::raw(display_path(&app.destination)),
        ]),
        Line::from(vec![
            Span::styled(" Layout       ", label),
            Span::raw(app.layout_raw.clone()),
            Span::styled("  [e]", key),
        ]),
        Line::from(vec![
            Span::styled(" Conflicts    ", label),
            Span::raw(app.conflict_policy.label()),
            Span::styled("  [c]", key),
        ]),
        Line::from(vec![
            Span::styled(" Delete       ", label),
            Span::styled(app.delete_mode.label(), delete_style),
            Span::styled("  [d]", key),
        ]),
    ];

    let block = Block::bordered()
        .title(" Transfer settings ")
        .border_style(Style::default().fg(Color::DarkGray));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_notice(frame: &mut Frame, app: &App, area: Rect) {
    let Some(notice) = &app.notice else {
        return;
    };
    let (prefix, style) = match notice.kind {
        NoticeKind::Info => (" i ", Style::default().fg(Color::Cyan)),
        NoticeKind::Warning => (" ! ", Style::default().fg(Color::Yellow)),
        NoticeKind::Error => (
            " x ",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
    };
    let max_text_chars = area.width.saturating_sub(4) as usize;
    let line = Line::from(vec![
        Span::styled(prefix, style.add_modifier(Modifier::BOLD)),
        Span::styled(truncate_chars(&notice.text, max_text_chars), style),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_none() {
        return collected;
    }
    let mut shortened: String = collected.chars().take(max_chars.saturating_sub(1)).collect();
    shortened.push('…');
    shortened
}

fn render_footer(frame: &mut Frame, app: &App, area: Rect) {
    let hints: Vec<Line<'static>> = if app.modal.is_some() {
        modal_hints(app)
    } else {
        match app.phase {
            Phase::Idle => vec![Line::from("r scan   ? help   q quit")],
            Phase::Scanning => vec![Line::from("q cancel and quit   ? help")],
            Phase::Review => vec![
                Line::from("j/k move   Space select   a all   e layout   c conflicts   d delete"),
                Line::from("Enter/t transfer   r rescan   ? help   q quit"),
            ],
            Phase::Planning | Phase::Copying => {
                vec![Line::from("Esc cancel transfer   q cancel and quit   ? help")]
            }
            Phase::Completed | Phase::Failed => {
                vec![Line::from("Esc/Enter back to review   r rescan   ? help   q quit")]
            }
        }
    };
    let paragraph = Paragraph::new(hints).style(Style::default().fg(Color::DarkGray));
    frame.render_widget(paragraph, area);
}

fn modal_hints(app: &App) -> Vec<Line<'static>> {
    let text = match &app.modal {
        Some(Modal::Help) => "Esc or q close help",
        Some(Modal::ConfirmTransfer) => "Enter/y confirm transfer   Esc/n cancel",
        Some(Modal::ConfirmCancelQuit) => "Enter/y cancel and quit   Esc/n keep working",
        Some(Modal::SourcePicker { .. }) => "j/k or arrows choose   Enter select   Esc cancel",
        Some(Modal::EditLayout(_)) => "Type to edit   Enter apply   Esc cancel",
        None => "",
    };
    vec![Line::from(text)]
}

fn render_copying(frame: &mut Frame, app: &App, area: Rect) {
    let progress = &app.progress;
    let plan = progress.plan.unwrap_or_default();
    let total_items = plan.total;
    let processed = progress.finished.len().min(total_items);

    let block = Block::bordered()
        .title(format!(" Copying  {processed}/{total_items} processed "))
        .border_style(Style::default().fg(Color::Yellow));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 3 {
        return;
    }

    let [gauge_area, _spacer, text_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);

    let ratio = if progress.total_bytes == 0 {
        1.0
    } else {
        (progress.bytes_done as f64 / progress.total_bytes as f64).clamp(0.0, 1.0)
    };
    let percent = (ratio * 100.0).round() as u16;
    let gauge = Gauge::default()
        .gauge_style(Style::default().fg(Color::Cyan).bg(Color::DarkGray))
        .ratio(ratio)
        .label(format!(
            "{} / {}  ({}%)",
            human_bytes(progress.bytes_done),
            human_bytes(progress.total_bytes),
            percent
        ));
    frame.render_widget(gauge, gauge_area);

    let copied = progress
        .finished
        .iter()
        .filter(|result| matches!(result.status, FileStatus::Copied { .. }))
        .count();
    let skipped = progress
        .finished
        .iter()
        .filter(|result| {
            matches!(
                result.status,
                FileStatus::SkippedIdentical { .. }
                    | FileStatus::SkippedExisting
                    | FileStatus::SkippedArchived
            )
        })
        .count();
    let failed = progress
        .finished
        .iter()
        .filter(|result| result.status.failed())
        .count();

    let plan_line = format!(
        "Plan  {} total: {} to copy ({} renamed), {} identical skipped",
        plan.total, plan.copy_count, plan.renamed_count, plan.skip_identical_count
    );
    let skipped_line = format!(
        "Skipped  {} existing, {} already archived",
        plan.skip_existing_count, plan.skip_archived_count
    );
    let delete_line = if plan.delete_count > 0 {
        format!(
            "Delete after verify  {} source file(s) will be removed from the card after successful checks",
            plan.delete_count
        )
    } else {
        "Delete after verify  OFF — source files stay on the card".to_string()
    };
    let current_line = match &progress.current_file {
        Some(file_name) => format!(
            "Current  {file_name}  ({} / {})",
            human_bytes(progress.current_file_done),
            human_bytes(progress.current_file_total)
        ),
        None => "Current  waiting for next file...".to_string(),
    };
    let processed_line = format!(
        "Processed  {}/{}  |  copied {}  skipped {}  failed {}",
        progress.finished.len(),
        total_items,
        copied,
        skipped,
        failed
    );
    let last_problem = progress
        .finished
        .iter()
        .rev()
        .find_map(|result| result.status.detail().map(|detail| (result, detail)));

    let mut lines = vec![
        Line::from(plan_line),
        Line::from(Span::styled(
            skipped_line,
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            delete_line,
            if plan.delete_count > 0 {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default().fg(Color::DarkGray)
            },
        )),
        Line::from(Span::styled(
            current_line,
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(processed_line),
    ];
    if let Some((result, detail)) = last_problem {
        lines.push(Line::from(Span::styled(
            format!("Latest issue  {}: {}", result.file_name, detail),
            Style::default().fg(Color::Red),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "Each file is written to a hidden temp file, BLAKE3-verified, then atomically moved into place.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: true }),
        text_area,
    );
}

fn render_completed(frame: &mut Frame, app: &App, area: Rect) {
    let Some(summary) = &app.summary else {
        let block = Block::bordered().title(" Transfer complete ");
        frame.render_widget(
            Paragraph::new("No summary is available.").block(block),
            area,
        );
        return;
    };

    let delete_errors = summary.delete_errors();
    let has_archive_errors = !summary.archive_errors.is_empty();
    let border = if summary.failed == 0 && delete_errors == 0 && !has_archive_errors {
        Color::Green
    } else {
        Color::Yellow
    };
    let block = Block::bordered()
        .title(" Transfer complete ")
        .border_style(Style::default().fg(border));

    let mut lines = vec![
        Line::from(Span::styled(
            if summary.failed == 0 && delete_errors == 0 && !has_archive_errors {
                " All operations finished cleanly."
            } else {
                " Finished with issues that need attention."
            },
            Style::default()
                .fg(border)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(format!(
            " {:<16}{}",
            "Destination",
            display_path(&app.destination)
        )),
        Line::from(format!(
            " {:<16}{} file(s), {}",
            "Copied",
            summary.copied,
            human_bytes(summary.bytes_copied)
        )),
        Line::from(format!(" {:<16}{}", "Renamed", summary.renamed)),
        Line::from(format!(
            " {:<16}{} identical, {} existing, {} archived",
            "Skipped",
            summary.skipped_identical,
            summary.skipped_existing,
            summary.skipped_archived
        )),
        Line::from(format!(
            " {:<16}{}",
            "Sources removed", summary.deleted_sources
        )),
        Line::from(format!(" {:<16}{}", "Failed", summary.failed)),
    ];

    if delete_errors > 0 {
        lines.push(Line::from(Span::styled(
            format!(" Source deletions not completed: {delete_errors}"),
            Style::default().fg(Color::Yellow),
        )));
    }

    if has_archive_errors {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!(
                " Staging folder issues: {} (verified copies still completed)",
                summary.archive_errors.len()
            ),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
        for error in &summary.archive_errors {
            lines.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(
                    format!("{}: ", error.folder.display()),
                    Style::default().fg(Color::Yellow),
                ),
                Span::raw(error.message.clone()),
            ]));
        }
    }

    let problems = collect_problems(&summary.results);
    if !problems.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " Files needing attention",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
        for (file_name, detail) in &problems {
            lines.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(format!("{file_name}  "), Style::default().fg(Color::Red)),
                Span::raw(detail.clone()),
            ]));
        }
    }

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        area,
    );
}

fn collect_problems(results: &[FileResult]) -> Vec<(String, String)> {
    results
        .iter()
        .filter_map(|result| {
            let detail = result.status.detail()?;
            Some((result.file_name.clone(), detail))
        })
        .collect()
}

fn render_failed(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered()
        .title(" Failed ")
        .border_style(Style::default().fg(Color::Red));
    let lines = vec![
        Line::from(Span::styled(
            " The operation could not be completed.",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(format!(
            " {}",
            app.error.clone().unwrap_or_else(|| "Unknown error".to_string())
        )),
        Line::from(""),
        Line::from(" Press Esc or Enter to return to review, r to rescan, q to quit."),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        area,
    );
}

fn render_modal(frame: &mut Frame, app: &App, area: Rect) {
    let Some(modal) = &app.modal else {
        return;
    };
    match modal {
        Modal::Help => render_help_modal(frame, area),
        Modal::ConfirmTransfer => render_confirm_modal(frame, app, area),
        Modal::ConfirmCancelQuit => render_cancel_quit_modal(frame, app, area),
        Modal::SourcePicker { index } => render_source_picker(frame, app, area, *index),
        Modal::EditLayout(editor) => render_layout_editor(frame, app, area, editor),
    }
}

fn render_help_modal(frame: &mut Frame, area: Rect) {
    let rect = centered_rect(area, 72, 21);
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .title(" Help ")
        .border_style(Style::default().fg(Color::Cyan));
    let lines = vec![
        key_line("j/k, arrows", "Move selection"),
        key_line("PgUp/PgDn", "Move by 10 rows"),
        key_line("Home/End", "First / last file"),
        key_line("Space", "Toggle current file"),
        key_line("a", "Select all / none"),
        key_line("e", "Edit layout template"),
        key_line("c", "Cycle conflict policy"),
        key_line("d", "Toggle delete-after-verify"),
        key_line("Enter, t", "Start transfer from review"),
        key_line("r", "Rescan card"),
        key_line("Esc", "Cancel transfer / dismiss result"),
        key_line("q, Ctrl+C", "Quit (asks first while busy)"),
        Line::from(""),
        Line::from("No overwrites; identical files are skipped, collisions get a suffix."),
        Line::from("Copies use hidden temp files, BLAKE3 verification and atomic renames."),
        Line::from("Delete-after-verify is off by default; the card stays untouched."),
        Line::from("Every target folder gets _archive/; the app never deletes inside it."),
        Line::from("Identical files already in _archive/ are skipped as already archived."),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .block(block),
        rect,
    );
}

fn key_line(key: &'static str, description: &'static str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!(" {key:<12}"),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(description),
    ])
}

fn render_confirm_modal(frame: &mut Frame, app: &App, area: Rect) {
    let delete_on = app.delete_mode == DeleteMode::DeleteAfterVerify;
    let rect = centered_rect(area, 76, 15);
    frame.render_widget(Clear, rect);
    let border = if delete_on { Color::Red } else { Color::Yellow };
    let block = Block::bordered()
        .title(" Confirm transfer ")
        .border_style(Style::default().fg(border));

    let mut lines = vec![
        modal_field("Destination", display_path(&app.destination)),
        modal_field("Layout", app.layout_raw.clone()),
        modal_field(
            "Selected",
            format!(
                "{} file(s), {}",
                app.selected_count(),
                human_bytes(app.selected_bytes())
            ),
        ),
        modal_field("Conflicts", app.conflict_policy.label().to_string()),
        Line::from(vec![
            Span::styled(" Delete mode  ", Style::default().fg(Color::Cyan)),
            Span::styled(
                app.delete_mode.label(),
                if delete_on {
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Green)
                },
            ),
        ]),
        Line::from(""),
    ];

    if delete_on {
        lines.push(Line::from(Span::styled(
            "Sources are removed from the card only after verification.",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(
            "Existing destination files are never modified or overwritten.",
        ));
    } else {
        lines.push(Line::from(
            "Source files stay on the card. Existing destination files are never modified.",
        ));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Enter or y: transfer now      Esc or n: cancel",
        Style::default().fg(Color::Cyan),
    )));
    lines.push(Line::from(
        "Files are planned against existing content first; identical copies are skipped.",
    ));

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .block(block),
        rect,
    );
}

fn render_cancel_quit_modal(frame: &mut Frame, app: &App, area: Rect) {
    let rect = centered_rect(area, 66, 9);
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .title(" Cancel and quit? ")
        .border_style(Style::default().fg(Color::Yellow));
    let activity = if app.phase == Phase::Scanning {
        "A card scan is in progress."
    } else {
        "A transfer is in progress."
    };
    let lines = vec![
        Line::from(Span::styled(
            activity,
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from("Cancelling is safe: the current temporary file is removed and finished files stay."),
        Line::from(""),
        Line::from(Span::styled(
            "Enter or y: cancel and quit      Esc or n: keep working",
            Style::default().fg(Color::Cyan),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .block(block),
        rect,
    );
}

fn render_source_picker(frame: &mut Frame, app: &App, area: Rect, index: usize) {
    let content_rows = app.candidates.len() as u16 + 4;
    let height = content_rows.clamp(7, 18);
    let rect = centered_rect(area, 76, height);
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .title(" Choose a source card ")
        .border_style(Style::default().fg(Color::Cyan));

    let mut lines = Vec::new();
    if app.candidates.is_empty() {
        lines.push(Line::from("No mounted cards with a DCIM folder were found."));
    } else {
        for (candidate_index, candidate) in app.candidates.iter().enumerate() {
            let selected = candidate_index == index;
            let prefix = if selected { "› " } else { "  " };
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let removable = if candidate.removable {
                "  [removable]"
            } else {
                ""
            };
            lines.push(Line::from(vec![
                Span::styled(prefix, style),
                Span::styled(candidate.name.clone(), style),
                Span::styled(
                    format!("  {}", candidate.root.display()),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::styled(removable, Style::default().fg(Color::Green)),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "j/k or arrows: choose      Enter: select      Esc: cancel",
        Style::default().fg(Color::Cyan),
    )));

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        rect,
    );
}

fn render_layout_editor(frame: &mut Frame, app: &App, area: Rect, editor: &LayoutEditor) {
    let rect = centered_rect(area, 78, 11);
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .title(" Edit layout template ")
        .border_style(Style::default().fg(Color::Cyan));

    let mut input_spans = vec![Span::styled(
        " > ",
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )];
    input_spans.extend(cursor_spans(&editor.input));

    let mut lines = vec![
        Line::from(Span::styled(
            " Fields: {camera} {year} {month} {day} {date}  (inside destination)",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(input_spans),
    ];

    match &editor.error {
        Some(error) => lines.push(Line::from(Span::styled(
            format!("   {error}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ))),
        None => lines.push(Line::from("")),
    }

    let preview = layout_preview_line(app, &editor.input.value);
    lines.push(preview);
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " Enter: apply      Esc: cancel",
        Style::default().fg(Color::Cyan),
    )));

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        rect,
    );
}

fn layout_preview_line(app: &App, raw: &str) -> Line<'static> {
    match parse_template(raw) {
        Ok(template) => {
            let (preview, sample) = match app
                .files
                .iter()
                .zip(&app.selected)
                .find(|(_, selected)| **selected)
            {
                Some((file, _)) => (preview_relative_path(&template, file).display().to_string(), false),
                None => (preview_with_sample(&template), true),
            };
            let mut spans = vec![
                Span::styled(" Preview  ", Style::default().fg(Color::DarkGray)),
                Span::raw(preview),
            ];
            if sample {
                spans.push(Span::styled(
                    "  (sample metadata)",
                    Style::default().fg(Color::DarkGray),
                ));
            }
            Line::from(spans)
        }
        Err(_) => Line::from(Span::styled(
            " Preview  (fix the template to see a preview)",
            Style::default().fg(Color::DarkGray),
        )),
    }
}

fn cursor_spans(input: &TextInput) -> Vec<Span<'static>> {
    let chars: Vec<char> = input.value.chars().collect();
    let cursor = input.cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let current = chars
        .get(cursor)
        .map(|ch| ch.to_string())
        .unwrap_or_else(|| " ".to_string());
    let after: String = if cursor < chars.len() {
        chars[cursor + 1..].iter().collect()
    } else {
        String::new()
    };

    let mut spans = vec![
        Span::raw(before),
        Span::styled(
            current,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if !after.is_empty() {
        spans.push(Span::raw(after));
    }
    spans
}

fn modal_field(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!(" {label:<13}"),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(value),
    ])
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let max_width = area.width.saturating_sub(2).max(1);
    let max_height = area.height.saturating_sub(2).max(1);
    let width = width.min(max_width);
    let height = height.min(max_height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppConfig;
    use crate::discover::SourceCard;
    use crate::domain::{CaptureDate, MediaFile};
    use crate::generated::catalog::MediaKind;
    use crate::generated::policies::{ConflictPolicy, DeleteMode};
    use crate::plan::PlanSummary;
    use crate::transfer::{ArchiveError, ExecutionSummary};
    use crate::worker::WorkerEvent;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    fn dummy_file(index: usize) -> MediaFile {
        MediaFile {
            source_path: PathBuf::from(format!("/card/DCIM/100MSDCF/DSC0000{index}.JPG")),
            relative_source: PathBuf::from(format!("DCIM/100MSDCF/DSC0000{index}.JPG")),
            file_name: format!("DSC0000{index}.JPG"),
            size: 1024 * index as u64,
            modified: UNIX_EPOCH + Duration::from_secs(1_780_000_000),
            kind: MediaKind::Jpeg,
            camera: "SONY ILCE-7C".into(),
            capture_date: CaptureDate::new(2026, 12, 17).unwrap(),
        }
    }

    fn review_app() -> App {
        let mut app = App::new(AppConfig {
            destination: PathBuf::from("/home/test/Pictures"),
            layout_raw: "{camera}/{year}/{date}".into(),
            conflict_policy: ConflictPolicy::SkipIdentical,
            delete_mode: DeleteMode::Keep,
        })
        .unwrap();
        let source = SourceCard {
            root: PathBuf::from("/run/media/test/CARD"),
            dcim: PathBuf::from("/run/media/test/CARD/DCIM"),
            name: "CARD".into(),
            removable: true,
        };
        app.start_scan_from_idle(source.clone());
        app.take_commands();
        app.handle_worker_event(WorkerEvent::ScanSucceeded {
            source,
            files: vec![dummy_file(1), dummy_file(2)],
            warnings: Vec::new(),
        });
        app
    }

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buffer.cell((x, y)).unwrap().symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn renders_review_screen_with_files_and_settings() {
        let mut app = review_app();
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Review"), "{screen}");
        assert!(screen.contains("DSC00001.JPG"), "{screen}");
        assert!(screen.contains("SONY ILCE-7C"), "{screen}");
        assert!(screen.contains("SONY_ILCE-7C/2026/2026-12-17"), "{screen}");
        assert!(screen.contains("Transfer settings"), "{screen}");
        assert!(screen.contains("/home/test/Pictures"), "{screen}");
        assert!(screen.contains("Keep card intact"), "{screen}");
        assert!(screen.contains("Skip identical"), "{screen}");
        assert!(screen.contains("2/2 selected"), "{screen}");
    }

    #[test]
    fn renders_small_terminal_message() {
        let mut app = review_app();
        let screen = render(&mut app, 50, 12);
        assert!(screen.contains("Terminal too small"), "{screen}");
        assert!(screen.contains("72x20"), "{screen}");
    }

    #[test]
    fn renders_confirm_modal_and_delete_warning() {
        let mut app = review_app();
        app.modal = Some(Modal::ConfirmTransfer);
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Confirm transfer"), "{screen}");
        assert!(screen.contains("Enter or y"), "{screen}");
        assert!(screen.contains("Source files stay on the card"), "{screen}");

        app.delete_mode = DeleteMode::DeleteAfterVerify;
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Sources are removed from the card only after verification"), "{screen}");
        assert!(screen.contains("never modified"), "{screen}");
    }

    #[test]
    fn renders_help_and_layout_editor_modals() {
        let mut app = review_app();
        app.modal = Some(Modal::Help);
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Move selection"), "{screen}");
        assert!(screen.contains("Delete-after-verify is off by default; the card stays untouched."), "{screen}");
        assert!(screen.contains("Every target folder gets _archive/; the app never deletes inside it."), "{screen}");
        assert!(screen.contains("Identical files already in _archive/ are skipped as already archived."), "{screen}");

        app.modal = Some(Modal::EditLayout(LayoutEditor {
            input: TextInput::new("{camera}/../{date}"),
            error: Some("folder component '..' is not a safe relative name".into()),
        }));
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Edit layout template"), "{screen}");
        assert!(screen.contains("not a safe relative name"), "{screen}");
        assert!(screen.contains("fix the template"), "{screen}");

        app.modal = Some(Modal::EditLayout(LayoutEditor {
            input: TextInput::new("{camera}/{year}/{date}"),
            error: None,
        }));
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Preview"), "{screen}");
        assert!(screen.contains("DSC00001.JPG"), "{screen}");
    }

    #[test]
    fn renders_source_picker_and_cancel_quit_modals() {
        let mut app = review_app();
        app.phase = Phase::Idle;
        app.candidates = vec![
            SourceCard {
                root: PathBuf::from("/Volumes/CARD_A"),
                dcim: PathBuf::from("/Volumes/CARD_A/DCIM"),
                name: "CARD_A".into(),
                removable: true,
            },
            SourceCard {
                root: PathBuf::from("/Volumes/CARD_B"),
                dcim: PathBuf::from("/Volumes/CARD_B/DCIM"),
                name: "CARD_B".into(),
                removable: false,
            },
        ];
        app.modal = Some(Modal::SourcePicker { index: 1 });
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Choose a source card"), "{screen}");
        assert!(screen.contains("CARD_A"), "{screen}");
        assert!(screen.contains("CARD_B"), "{screen}");
        assert!(screen.contains("[removable]"), "{screen}");

        app.phase = Phase::Copying;
        app.modal = Some(Modal::ConfirmCancelQuit);
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Cancel and quit?"), "{screen}");
        assert!(screen.contains("A transfer is in progress."), "{screen}");
    }

    #[test]
    fn renders_copying_and_completed_screens() {
        let mut app = review_app();
        app.phase = Phase::Copying;
        app.plan_summary = Some(PlanSummary {
            total: 2,
            copy_count: 2,
            bytes_to_copy: 3072,
            ..PlanSummary::default()
        });
        app.progress = crate::app::CopyProgress {
            plan: app.plan_summary,
            total_bytes: 3072,
            bytes_done: 1536,
            current_file: Some("DSC00002.JPG".into()),
            current_file_done: 512,
            current_file_total: 2048,
            finished: vec![],
        };
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Copying"), "{screen}");
        assert!(screen.contains("1.5 KiB / 3.0 KiB"), "{screen}");
        assert!(screen.contains("DSC00002.JPG"), "{screen}");
        assert!(screen.contains("Delete after verify  OFF"), "{screen}");

        app.phase = Phase::Completed;
        app.summary = Some(ExecutionSummary {
            total_items: 2,
            copied: 1,
            failed: 1,
            bytes_copied: 1024,
            results: vec![
                FileResult {
                    index: 0,
                    file_name: "DSC00001.JPG".into(),
                    status: FileStatus::Copied {
                        renamed: false,
                        source_deleted: false,
                        delete_error: None,
                    },
                },
                FileResult {
                    index: 1,
                    file_name: "DSC00002.JPG".into(),
                    status: FileStatus::Failed {
                        error: "Permission denied".into(),
                    },
                },
            ],
            ..ExecutionSummary::default()
        });
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Transfer complete"), "{screen}");
        assert!(screen.contains("1 file(s), 1.0 KiB"), "{screen}");
        assert!(screen.contains("Sources removed 0"), "{screen}");
        assert!(screen.contains("DSC00002.JPG"), "{screen}");
        assert!(screen.contains("Permission denied"), "{screen}");
    }

    #[test]
    fn renders_archived_skip_counts_and_staging_folder_errors() {
        let mut app = review_app();
        app.phase = Phase::Copying;
        let plan = PlanSummary {
            total: 3,
            copy_count: 1,
            skip_existing_count: 1,
            skip_archived_count: 1,
            bytes_to_copy: 1024,
            ..PlanSummary::default()
        };
        app.plan_summary = Some(plan);
        app.progress = crate::app::CopyProgress {
            plan: Some(plan),
            total_bytes: 1024,
            bytes_done: 0,
            finished: vec![],
            ..crate::app::CopyProgress::default()
        };
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Skipped  1 existing, 1 already archived"), "{screen}");
        assert!(screen.contains("0 identical skipped"), "{screen}");

        app.phase = Phase::Completed;
        app.summary = Some(ExecutionSummary {
            total_items: 3,
            copied: 1,
            skipped_existing: 1,
            skipped_archived: 1,
            bytes_copied: 1024,
            archive_errors: vec![ArchiveError {
                folder: PathBuf::from("/home/test/Pictures/SONY_ILCE-7C/2026/2026-12-17"),
                message: "/archive exists but is not a plain directory; staging folder not created".into(),
            }],
            ..ExecutionSummary::default()
        });
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Finished with issues that need attention."), "{screen}");
        assert!(screen.contains("0 identical, 1 existing, 1 archived"), "{screen}");
        assert!(screen.contains("Staging folder issues: 1"), "{screen}");
        assert!(screen.contains("not a plain directory"), "{screen}");
    }

    #[test]
    fn renders_idle_scanning_planning_and_failed_screens() {
        let mut app = review_app();
        app.phase = Phase::Idle;
        app.source = None;
        app.notice = Some(crate::app::Notice::error("No card found"));
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Ready"), "{screen}");
        assert!(screen.contains("No card found"), "{screen}");

        app.phase = Phase::Scanning;
        app.scan_found = 19;
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Scanning card"), "{screen}");
        assert!(screen.contains("19 supported image(s)"), "{screen}");

        app.phase = Phase::Planning;
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Planning transfer"), "{screen}");
        assert!(screen.contains("Checking duplicates"), "{screen}");

        app.phase = Phase::Failed;
        app.error = Some("Permission denied while reading /Volumes/CARD".into());
        let screen = render(&mut app, 100, 28);
        assert!(screen.contains("Failed"), "{screen}");
        assert!(screen.contains("Permission denied"), "{screen}");
        assert!(screen.contains("Esc or Enter"), "{screen}");
    }
}
