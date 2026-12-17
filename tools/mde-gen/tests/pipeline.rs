use std::fs;
use std::path::PathBuf;

use mde_gen::generate::generate;
use mde_gen::metamodel::Metamodel;
use mde_gen::parser::{Model, parse_model};
use mde_gen::validate::{Diagnostic, validate};
use mde_gen::{generate_from_paths, verify_generated_files};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn metamodel_path() -> PathBuf {
    workspace_root().join("mde/metamodel/intake.toml")
}

fn model_path() -> PathBuf {
    workspace_root().join("mde/models/sd-reader.intake")
}

fn generated_dir() -> PathBuf {
    workspace_root().join("src/generated")
}

fn load_metamodel() -> Metamodel {
    let source = fs::read_to_string(metamodel_path()).unwrap();
    Metamodel::load(&source).unwrap()
}

fn load_model_source() -> String {
    fs::read_to_string(model_path()).unwrap()
}

fn load_model() -> Model {
    parse_model(&load_model_source()).unwrap()
}

fn codes(diagnostics: &[Diagnostic]) -> Vec<&str> {
    diagnostics.iter().map(|d| d.code.as_str()).collect()
}

#[test]
fn shipped_model_is_valid() {
    let meta = load_metamodel();
    let model = load_model();
    let diagnostics = validate(&model, &meta);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn checked_in_generated_code_is_current() {
    let files = generate_from_paths(&metamodel_path(), &model_path()).unwrap();
    let differences = verify_generated_files(&generated_dir(), &files);
    assert!(
        differences.is_empty(),
        "generated code is stale; run `cargo run -p mde-gen -- generate`:\n{}",
        differences.join("\n")
    );
}

#[test]
fn generation_is_deterministic() {
    let meta = load_metamodel();
    let model = load_model();
    let first = generate(&model, &meta).unwrap();
    let second = generate(&model, &meta).unwrap();
    assert_eq!(first, second);
    assert!(first.contains_key("mod.rs"));
    assert!(first.contains_key("catalog.rs"));
    assert!(first.contains_key("layout.rs"));
    assert!(first.contains_key("metadata.rs"));
    assert!(first.contains_key("policies.rs"));
    assert!(first.contains_key("workflow.rs"));
}

#[test]
fn generated_content_reflects_the_model() {
    let files = generate_from_paths(&metamodel_path(), &model_path()).unwrap();
    assert!(files["layout.rs"].contains("pub const DEFAULT_TEMPLATE: &str = \"{camera}/{year}/{date}\";"));
    assert!(files["metadata.rs"].contains("or(facts.file_modified)"));
    assert!(files["catalog.rs"].contains("\"arw\""));
    assert!(files["workflow.rs"].contains("pub const INITIAL_PHASE: Phase = Phase::Idle;"));
    assert!(files["policies.rs"].contains("pub const ARCHIVE_DIR_NAME: &str = \"_archive\";"));
}

#[test]
fn rejects_unsafe_archive_directory_names() {
    let meta = load_metamodel();
    for replacement in [
        "  archive_dir \"bad/name\";",
        "  archive_dir \"..\";",
        "  archive_dir \"\";",
        "  archive_dir \" spaced\";",
    ] {
        let source = load_model_source().replace("  archive_dir \"_archive\";", replacement);
        let model = parse_model(&source).unwrap();
        let diagnostics = validate(&model, &meta);
        assert!(
            codes(&diagnostics).contains(&"defaults/invalid-archive-dir"),
            "expected invalid archive dir for {replacement:?}, got {diagnostics:?}"
        );
    }
}

#[test]
fn rejects_archive_directory_colliding_with_a_layout_component() {
    let meta = load_metamodel();
    let source = load_model_source()
        .replace(
            "layout camera_year_date = \"{camera}/{year}/{date}\";",
            "layout camera_year_date = \"{camera}/{year}/_archive\";",
        );
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"defaults/archive-dir-collides-with-layout"));
}

#[test]
fn rejects_duplicate_extensions_across_media_kinds() {
    let meta = load_metamodel();
    let source = load_model_source().replace(
        "media heif { extensions [\"heic\", \"heif\"] }",
        "media heif { extensions [\"heic\", \"JPG\"] }",
    );
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"media/duplicate-extension"));
}

#[test]
fn rejects_invalid_enum_values_through_the_metamodel() {
    let meta = load_metamodel();
    let source = load_model_source().replace(
        "conflict_policy skip_identical;",
        "conflict_policy overwrite;",
    );
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"conformance/invalid-enum"));
}

#[test]
fn rejects_unknown_layout_fields() {
    let meta = load_metamodel();
    let source = load_model_source().replace(
        "layout camera_year_date = \"{camera}/{year}/{date}\";",
        "layout camera_year_date = \"{camera}/{year}/{dates}\";",
    );
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"layout/invalid-template"));
}

#[test]
fn rejects_path_traversal_in_layout_templates() {
    let meta = load_metamodel();
    let source = load_model_source().replace(
        "layout camera_year_date = \"{camera}/{year}/{date}\";",
        "layout camera_year_date = \"{camera}/../{date}\";",
    );
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"layout/invalid-template"));
}

#[test]
fn rejects_wrongly_typed_metadata_facts() {
    let meta = load_metamodel();
    let source = load_model_source().replace(
        "camera       combine  [make, model]",
        "camera       combine  [make, date_time_original]",
    );
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"metadata/camera-fact-not-string"));
}

#[test]
fn rejects_unknown_layout_reference_in_defaults() {
    let meta = load_metamodel();
    let source = load_model_source().replace("  layout camera_year_date;", "  layout missing_layout;");
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"defaults/unknown-layout"));
}

#[test]
fn rejects_duplicate_and_unreachable_workflow_phases() {
    let meta = load_metamodel();
    let source = load_model_source()
        .replace("completed, failed;", "completed, failed, paused;");
    let model = parse_model(&source).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"workflow/unreachable-phase"));

    let duplicated = load_model_source().replace(
        "  transition plan_ready:             planning -> copying;",
        "  transition plan_ready:             planning -> copying;\n  transition plan_ready:             planning -> copying;",
    );
    let model = parse_model(&duplicated).unwrap();
    let diagnostics = validate(&model, &meta);
    assert!(codes(&diagnostics).contains(&"workflow/duplicate-transition"));
}

#[test]
fn parser_reports_locations_and_rejects_unknown_syntax() {
    let err = parse_model("package sd_reader\n").unwrap_err();
    assert!(err.contains("expected ';'"), "{err}");

    let err = parse_model("package sd_reader; frobnicate x;").unwrap_err();
    assert!(err.contains("unknown top-level declaration"), "{err}");
}

#[test]
fn generation_refuses_invalid_models() {
    let meta = load_metamodel();
    let source = load_model_source().replace("delete_mode keep;", "delete_mode shred;");
    let model = parse_model(&source).unwrap();
    let err = generate(&model, &meta).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("conformance/invalid-enum"), "{text}");
}
