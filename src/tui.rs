use std::io::{self, Stdout};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crossterm::cursor;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::app::{App, AppCommand, AppConfig};
use crate::discover::SourceCard;
use crate::ui;
use crate::worker::{WorkerEvent, spawn_scan, spawn_transfer};

const TICK: Duration = Duration::from_millis(50);

/// Runs the interactive TUI until the user quits.
///
/// Restores the terminal on normal exit and on panics.
pub fn run_tui(initial_source: Option<SourceCard>, config: AppConfig) -> Result<(), String> {
    let mut app = App::new(config)?;

    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        original_hook(panic_info);
    }));

    let mut terminal = setup_terminal()?;
    let _guard = TerminalGuard;

    let (tx, rx) = mpsc::channel::<WorkerEvent>();
    let mut worker: Option<JoinHandle<()>> = None;
    let mut last_cancel: Option<Arc<AtomicBool>> = None;

    if let Some(source) = initial_source {
        app.start_scan_from_idle(source);
    } else {
        app.bootstrap();
    }

    let run_result = (|| -> Result<(), String> {
        loop {
            while let Ok(event) = rx.try_recv() {
                app.handle_worker_event(event);
            }

            for command in app.take_commands() {
                if let Some(previous) = worker.take() {
                    let _ = previous.join();
                }
                match command {
                    AppCommand::Scan { source, cancel } => {
                        last_cancel = Some(cancel.clone());
                        worker = Some(spawn_scan(source, tx.clone(), cancel));
                    }
                    AppCommand::Transfer {
                        files,
                        options,
                        cancel,
                    } => {
                        last_cancel = Some(cancel.clone());
                        worker = Some(spawn_transfer(files, options, tx.clone(), cancel));
                    }
                }
            }

            // If a worker panicked without sending a final event, do not hang
            // while waiting to quit.
            if app.quit_after_worker
                && worker.as_ref().is_some_and(|handle| handle.is_finished())
            {
                if let Some(handle) = worker.take() {
                    let _ = handle.join();
                }
                app.should_quit = true;
            }

            terminal
                .draw(|frame| ui::draw(frame, &mut app))
                .map_err(|err| format!("terminal draw failed: {err}"))?;

            if app.should_quit {
                break;
            }

            if event::poll(TICK).map_err(|err| format!("input poll failed: {err}"))? {
                loop {
                    let ev = event::read().map_err(|err| format!("input read failed: {err}"))?;
                    if let Event::Key(key) = ev
                        && matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
                        && !app.quit_after_worker
                    {
                        app.handle_key(key);
                        if app.should_quit {
                            break;
                        }
                    }
                    if !event::poll(Duration::ZERO).unwrap_or(false) {
                        break;
                    }
                }
            } else {
                app.tick();
            }
        }
        Ok(())
    })();

    if let Some(cancel) = last_cancel {
        cancel.store(true, Ordering::Relaxed);
    }
    if let Some(handle) = worker {
        let _ = handle.join();
    }
    let _ = terminal.show_cursor();
    drop(_guard);
    run_result
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>, String> {
    enable_raw_mode().map_err(|err| format!("cannot enable raw mode: {err}"))?;
    if let Err(err) = execute!(io::stdout(), EnterAlternateScreen, cursor::Hide) {
        let _ = disable_raw_mode();
        return Err(format!("cannot enter alternate screen: {err}"));
    }
    let backend = CrosstermBackend::new(io::stdout());
    match Terminal::new(backend) {
        Ok(terminal) => Ok(terminal),
        Err(err) => {
            restore_terminal();
            Err(format!("cannot initialize terminal: {err}"))
        }
    }
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, cursor::Show);
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}
