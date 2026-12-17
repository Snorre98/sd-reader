use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mde_gen::{
    MdeError, generate_from_paths, parse_and_validate, verify_generated_files,
    write_generated_files,
};

#[derive(Debug, Parser)]
#[command(
    name = "mde-gen",
    version,
    about = "Validate Intake M1 models against the M2 metamodel and generate Rust code"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Parse and validate the model without writing files.
    Check {
        /// Path to the M2 metamodel (TOML).
        #[arg(long)]
        metamodel: Option<PathBuf>,
        /// Path to the M1 model (.intake).
        #[arg(long)]
        model: Option<PathBuf>,
    },
    /// Validate the model and regenerate files under src/generated.
    Generate {
        /// Path to the M2 metamodel (TOML).
        #[arg(long)]
        metamodel: Option<PathBuf>,
        /// Path to the M1 model (.intake).
        #[arg(long)]
        model: Option<PathBuf>,
        /// Output directory for generated Rust files.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Check that src/generated is byte-identical to regenerated output.
    Verify {
        /// Path to the M2 metamodel (TOML).
        #[arg(long)]
        metamodel: Option<PathBuf>,
        /// Path to the M1 model (.intake).
        #[arg(long)]
        model: Option<PathBuf>,
        /// Output directory for generated Rust files.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("tools/mde-gen lives two levels below the workspace root")
        .to_path_buf()
}

fn resolve_paths(
    metamodel: Option<PathBuf>,
    model: Option<PathBuf>,
    out: Option<PathBuf>,
) -> (PathBuf, PathBuf, PathBuf) {
    let root = workspace_root();
    (
        metamodel.unwrap_or_else(|| root.join("mde/metamodel/intake.toml")),
        model.unwrap_or_else(|| root.join("mde/models/sd-reader.intake")),
        out.unwrap_or_else(|| root.join("src/generated")),
    )
}

fn run(cli: Cli) -> Result<(), MdeError> {
    match cli.command {
        Command::Check { metamodel, model } => {
            let (metamodel, model, _) = resolve_paths(metamodel, model, None);
            parse_and_validate(&metamodel, &model)?;
            println!("model is valid: {}", model.display());
        }
        Command::Generate {
            metamodel,
            model,
            out,
        } => {
            let (metamodel, model, out) = resolve_paths(metamodel, model, out);
            let files = generate_from_paths(&metamodel, &model)?;
            write_generated_files(&out, &files)?;
            println!(
                "generated {} files in {}",
                files.len(),
                out.display()
            );
        }
        Command::Verify {
            metamodel,
            model,
            out,
        } => {
            let (metamodel, model, out) = resolve_paths(metamodel, model, out);
            let files = generate_from_paths(&metamodel, &model)?;
            let differences = verify_generated_files(&out, &files);
            if differences.is_empty() {
                println!("generated code is up to date: {}", out.display());
            } else {
                return Err(MdeError::Drift(differences));
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
