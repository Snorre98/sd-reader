pub mod extract;
pub mod model;
pub mod render;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::extract::extract_all;
use crate::model::{
    Layout, Manifest, load_layout, load_manifest, validate_layout, validate_view_data,
    value_to_pretty,
};
use crate::render::render_view;

pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("tools/diagram-gen lives two levels below the workspace root")
        .to_path_buf()
}

fn render_all_at(root: &Path) -> Result<(Manifest, BTreeMap<PathBuf, Vec<u8>>), String> {
    let manifest = load_manifest(root)?;
    let extracted = extract_all(root, &manifest)?;
    let mut outputs = BTreeMap::new();

    for (entry, view) in &extracted {
        validate_view_data(view, root)?;
        let layout_path = root.join(&entry.layout);
        let layout: Layout = load_layout(&layout_path)?;
        validate_layout(view, &layout)?;
        let data = value_to_pretty(view)?;
        let drawio = render_view(entry, view, &layout)?;
        outputs.insert(PathBuf::from(&entry.view_data), data.into_bytes());
        outputs.insert(PathBuf::from(&entry.outputs[0]), drawio.into_bytes());
    }
    Ok((manifest, outputs))
}

pub fn generate(root: &Path) -> Result<usize, String> {
    let (_, outputs) = render_all_at(root)?;
    for (relative, contents) in &outputs {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        fs::write(&path, contents).map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    }
    Ok(outputs.len())
}

pub fn verify(root: &Path) -> Result<(), String> {
    let (manifest, outputs) = render_all_at(root)?;
    let mut differences = Vec::new();

    for (relative, expected) in &outputs {
        let path = root.join(relative);
        match fs::read(&path) {
            Ok(actual) if actual == *expected => {}
            Ok(_) => differences.push(format!("{}: content differs from generated output", relative.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                differences.push(format!("{}: missing", relative.display()));
            }
            Err(err) => differences.push(format!("{}: cannot read ({err})", relative.display())),
        }
    }

    let expected: BTreeSet<PathBuf> = outputs.keys().cloned().collect();
    let mut actual = BTreeSet::new();
    for directory in ["diagrams/data", "diagrams/generated"] {
        let dir = root.join(directory);
        if dir.exists() {
            collect_files(root, &dir, &mut actual)?;
        }
    }
    for extra in actual.difference(&expected) {
        differences.push(format!("{}: unexpected generated file", extra.display()));
    }

    for view in &manifest.views {
        if !outputs.contains_key(&PathBuf::from(&view.view_data)) {
            differences.push(format!("view '{}': missing view_data output", view.id));
        }
    }

    if differences.is_empty() {
        Ok(())
    } else {
        differences.sort();
        Err(format!("diagram drift detected:\n{}", differences.join("\n")))
    }
}

fn collect_files(root: &Path, dir: &Path, files: &mut BTreeSet<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("cannot read directory entry: {err}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files)?;
        } else if path.is_file() {
            let relative = path.strip_prefix(root).map_err(|err| err.to_string())?;
            files.insert(relative.to_path_buf());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Layout, Node, Page, ViewData, validate_layout, validate_source_ref};

    fn root() -> PathBuf {
        workspace_root()
    }

    #[test]
    fn generation_is_deterministic_and_complete() {
        let first = render_all_at(&root()).expect("first render");
        let second = render_all_at(&root()).expect("second render");
        assert_eq!(first.1, second.1);

        let ids: Vec<&str> = first.0.views.iter().map(|view| view.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "01-context",
                "02-components",
                "03-intake-metamodel",
                "04-sd-reader-model",
                "05-verified-transfer"
            ]
        );
        assert_eq!(first.1.len(), 10);
        let expected_counts = [
            ("01-context", 5, 7),
            ("02-components", 10, 16),
            ("03-intake-metamodel", 12, 13),
            ("04-sd-reader-model", 9, 9),
            ("05-verified-transfer", 13, 15),
        ];
        for view in &first.0.views {
            let data = first.1.get(&PathBuf::from(&view.view_data)).expect("view data");
            let parsed: ViewData = serde_json::from_slice(data).expect("valid json");
            assert_eq!(parsed.view_id, view.id);

            let (_, nodes, edges) = expected_counts
                .iter()
                .find(|(id, _, _)| *id == view.id.as_str())
                .copied()
                .expect("expected view counts");
            assert_eq!(
                (parsed.nodes.len(), parsed.edges.len()),
                (nodes, edges),
                "{}",
                view.id
            );

            let output = first.1.get(&PathBuf::from(&view.outputs[0])).expect("drawio output");
            let xml = String::from_utf8(output.clone()).expect("utf8 xml");
            assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mxfile"));
            assert!(xml.contains("<mxCell id=\"0\"/>"));
            assert!(xml.contains("<mxCell id=\"1\" parent=\"0\"/>"));
            assert!(xml.contains("Generated by tools/diagram-gen"));
            assert!(!xml.contains("<!--"));
        }
    }

    #[test]
    fn source_anchor_validation_fails_loudly() {
        assert!(validate_source_ref(&root(), "README.md#Highlights").is_ok());
        let err = validate_source_ref(&root(), "README.md#no-such-heading").unwrap_err();
        assert!(err.contains("source anchor not found"));
        let err = validate_source_ref(&root(), "../outside.md").unwrap_err();
        assert!(err.contains("escapes the workspace"));
    }

    #[test]
    fn layout_must_cover_every_semantic_node() {
        let view = ViewData {
            view_id: "test".into(),
            title: "Test".into(),
            level: "test".into(),
            question: "?".into(),
            source_refs: vec!["README.md".into()],
            notes: Vec::new(),
            containers: Vec::new(),
            nodes: vec![Node {
                id: "n1".into(),
                kind: "process".into(),
                label: "Node".into(),
                stereotype: None,
                details: Vec::new(),
                constraints: Vec::new(),
                covers: Vec::new(),
                container: None,
                source_ref: "README.md".into(),
            }],
            edges: Vec::new(),
            excluded: Vec::new(),
        };
        let layout = Layout {
            view_id: "test".into(),
            theme: "calm".into(),
            page: Page {
                width: 800,
                height: 600,
            },
            containers: BTreeMap::new(),
            vertices: BTreeMap::new(),
            edges: BTreeMap::new(),
        };
        let err = validate_layout(&view, &layout).unwrap_err();
        assert!(err.contains("vertex layout mismatch"));
    }
}
