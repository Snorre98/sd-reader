pub mod generate;
pub mod metamodel;
pub mod parser;
pub mod validate;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use thiserror::Error;

use crate::generate::generate;
use crate::metamodel::Metamodel;
use crate::parser::{Model, parse_model};
use crate::validate::{Diagnostic, validate};

/// Errors produced by the MDE pipeline.
#[derive(Debug, Error)]
pub enum MdeError {
    #[error("metamodel error: {0}")]
    Metamodel(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
    Validation(Vec<Diagnostic>),
    #[error("generation error: {0}")]
    Generate(String),
    #[error("generated files are out of date:\n{}", .0.join("\n"))]
    Drift(Vec<String>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Parses and validates an M1 model against an M2 metamodel file.
pub fn parse_and_validate(
    metamodel_path: &Path,
    model_path: &Path,
) -> Result<(Metamodel, Model), MdeError> {
    let metamodel_source = fs::read_to_string(metamodel_path)?;
    let metamodel = Metamodel::load(&metamodel_source)?;

    let model_source = fs::read_to_string(model_path)?;
    let model = parse_model(&model_source).map_err(MdeError::Parse)?;

    let diagnostics = validate(&model, &metamodel);
    if !diagnostics.is_empty() {
        return Err(MdeError::Validation(diagnostics));
    }

    Ok((metamodel, model))
}

/// Runs the full model-to-text pipeline in memory.
pub fn generate_from_paths(
    metamodel_path: &Path,
    model_path: &Path,
) -> Result<BTreeMap<String, String>, MdeError> {
    let (metamodel, model) = parse_and_validate(metamodel_path, model_path)?;
    generate(&model, &metamodel)
}

/// Writes generated files into `out_dir`, creating it if needed.
pub fn write_generated_files(
    out_dir: &Path,
    files: &BTreeMap<String, String>,
) -> Result<(), MdeError> {
    fs::create_dir_all(out_dir)?;
    for (name, contents) in files {
        fs::write(out_dir.join(name), contents)?;
    }
    Ok(())
}

/// Compares the generated files with the contents of `out_dir`.
/// Returns an empty vector when the directory is byte-identical to the model.
pub fn verify_generated_files(out_dir: &Path, files: &BTreeMap<String, String>) -> Vec<String> {
    let mut differences = Vec::new();

    for (name, expected) in files {
        let path = out_dir.join(name);
        match fs::read_to_string(&path) {
            Ok(actual) if actual == *expected => {}
            Ok(_) => differences.push(format!("{name}: content differs from generated output")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                differences.push(format!("{name}: missing"));
            }
            Err(err) => differences.push(format!("{name}: cannot read ({err})")),
        }
    }

    match fs::read_dir(out_dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !files.contains_key(&name) {
                    differences.push(format!("{name}: unexpected file in generated directory"));
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !files.is_empty() {
                differences.push(format!("{}: output directory is missing", out_dir.display()));
            }
        }
        Err(err) => differences.push(format!("{}: cannot list ({err})", out_dir.display())),
    }

    differences.sort();
    differences
}
