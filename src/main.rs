use std::process::ExitCode;

use clap::Parser;
use sd_reader::app::AppConfig;
use sd_reader::config::{expand_tilde, resolve_destination};
use sd_reader::discover::source_from_arg;
use sd_reader::generated::layout::DEFAULT_TEMPLATE;
use sd_reader::generated::policies::{
    DEFAULT_CONFLICT_POLICY, DEFAULT_DELETE_MODE, DEFAULT_DESTINATION,
};
use sd_reader::layout::parse_template;
use sd_reader::tui::run_tui;

#[derive(Debug, Parser)]
#[command(
    name = "sd-reader",
    version,
    about = "Copy photos from an SD card into your Pictures folder with a model-driven transfer policy"
)]
struct Cli {
    /// SD card mount root or DCIM directory (default: auto-detect mounted cards)
    #[arg(long, value_name = "PATH")]
    source: Option<String>,

    /// Destination directory (default: the operating system's Pictures directory)
    #[arg(long, value_name = "PATH")]
    dest: Option<String>,

    /// Folder layout template (default from the generated model)
    #[arg(long, value_name = "TEMPLATE")]
    layout: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("sd-reader: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let destination = match cli.dest.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => expand_tilde(raw),
        _ => resolve_destination(DEFAULT_DESTINATION),
    };

    let layout_raw = cli
        .layout
        .unwrap_or_else(|| DEFAULT_TEMPLATE.to_string());
    let template = parse_template(&layout_raw).map_err(|err| format!("invalid --layout: {err}"))?;

    let config = AppConfig {
        destination,
        layout_raw: template.raw,
        conflict_policy: DEFAULT_CONFLICT_POLICY,
        delete_mode: DEFAULT_DELETE_MODE,
    };

    let initial_source = match cli.source.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Some(source_from_arg(&expand_tilde(raw))?),
        _ => None,
    };

    run_tui(initial_source, config)
}
