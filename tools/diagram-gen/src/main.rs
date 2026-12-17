use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use diagram_gen::{generate, verify, workspace_root};

#[derive(Debug, Parser)]
#[command(
    name = "diagram-gen",
    version,
    about = "Generate and verify deterministic draw.io diagrams for sd-reader"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Validate sources and layouts, then write diagrams/data and diagrams/generated.
    Generate {
        /// Workspace root (defaults to this repository).
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Check that checked-in view data and draw.io outputs match regeneration.
    Verify {
        /// Workspace root (defaults to this repository).
        #[arg(long)]
        root: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = match &cli.command {
        Command::Generate { root } | Command::Verify { root } => {
            root.clone().unwrap_or_else(workspace_root)
        }
    };
    let result = match cli.command {
        Command::Generate { .. } => generate(&root).map(|count| {
            println!("generated {count} diagram artifacts under {}", root.join("diagrams").display());
        }),
        Command::Verify { .. } => verify(&root).map(|()| {
            println!("diagrams are up to date: {}", root.join("diagrams/generated").display());
        }),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
