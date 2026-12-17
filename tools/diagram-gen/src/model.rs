use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CALM_THEME: &str = "calm";

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub generator: String,
    pub views: Vec<ManifestView>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ManifestView {
    pub id: String,
    pub title: String,
    pub level: String,
    pub question: String,
    pub tool: String,
    pub origin: String,
    pub extractor: String,
    #[serde(default)]
    pub spec: Option<String>,
    pub canonical_sources: Vec<String>,
    pub view_data: String,
    pub layout: String,
    pub outputs: Vec<String>,
    pub validation: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ViewData {
    pub view_id: String,
    pub title: String,
    pub level: String,
    pub question: String,
    pub source_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub containers: Vec<Container>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<Exclusion>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub label: String,
    pub kind: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereotype: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    pub source_ref: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Edge {
    pub id: String,
    pub source: String,
    pub target: String,
    pub kind: String,
    pub label: String,
    pub source_ref: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Exclusion {
    pub source_id: String,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
pub struct Layout {
    pub view_id: String,
    pub theme: String,
    pub page: Page,
    #[serde(default)]
    pub containers: BTreeMap<String, ContainerLayout>,
    pub vertices: BTreeMap<String, VertexLayout>,
    #[serde(default)]
    pub edges: BTreeMap<String, EdgeLayout>,
}

#[derive(Debug, Deserialize, Default)]
pub struct EdgeLayout {
    #[serde(default)]
    pub waypoints: Vec<Point>,
}

#[derive(Debug, Deserialize)]
pub struct Point {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub width: i64,
    pub height: i64,
}

#[derive(Debug, Deserialize)]
pub struct ContainerLayout {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub role: String,
}

#[derive(Debug, Deserialize)]
pub struct VertexLayout {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub role: String,
}

pub const ROLES: &[&str] = &[
    "step",
    "decision",
    "start_end",
    "error",
    "data",
    "external",
    "container",
];

pub const NODE_KINDS: &[&str] = &[
    "actor",
    "system",
    "external_system",
    "datastore",
    "component",
    "generated_component",
    "shared_component",
    "concept",
    "enum",
    "instance",
    "start",
    "end",
    "process",
    "skip",
    "decision",
];

pub const EDGE_KINDS: &[&str] = &[
    "flow",
    "data",
    "async",
    "optional",
    "dependency",
    "composition",
    "association",
];

pub fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("cannot parse {}: {err}", path.display()))
}

pub fn load_manifest(root: &Path) -> Result<Manifest, String> {
    let manifest: Manifest = load_json(&root.join("diagrams/manifest.json"))?;
    validate_manifest(&manifest, root)?;
    Ok(manifest)
}

pub fn load_view_data(path: &Path) -> Result<ViewData, String> {
    load_json(path)
}

pub fn load_layout(path: &Path) -> Result<Layout, String> {
    load_json(path)
}

fn check_relative(path: &str, what: &str) -> Result<PathBuf, String> {
    if path.is_empty() {
        return Err(format!("{what}: path must not be empty"));
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return Err(format!("{what}: path must be relative: {path}"));
    }
    for component in candidate.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err(format!("{what}: path escapes the workspace: {path}")),
        }
    }
    Ok(candidate.to_path_buf())
}

fn validate_manifest(manifest: &Manifest, root: &Path) -> Result<(), String> {
    if manifest.generator.trim().is_empty() {
        return Err("manifest: generator must not be empty".into());
    }
    if manifest.views.is_empty() {
        return Err("manifest: no views declared".into());
    }
    let mut ids = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    for view in &manifest.views {
        if !ids.insert(view.id.as_str()) {
            return Err(format!("manifest: duplicate view id '{}'", view.id));
        }
        if view.tool != "drawio" {
            return Err(format!("manifest: view '{}' must use tool drawio", view.id));
        }
        if view.origin != "generated" {
            return Err(format!("manifest: view '{}' must have origin generated", view.id));
        }
        if !matches!(view.extractor.as_str(), "curated_spec" | "m2_metamodel" | "m1_intake") {
            return Err(format!("manifest: view '{}' has unknown extractor '{}'", view.id, view.extractor));
        }
        if view.extractor == "curated_spec" {
            let spec = view.spec.as_deref().ok_or_else(|| format!("manifest: curated view '{}' needs spec", view.id))?;
            check_relative(spec, "manifest.spec")?;
        } else if view.spec.is_some() {
            return Err(format!("manifest: extracted view '{}' must not declare spec", view.id));
        }
        for source in &view.canonical_sources {
            let path = check_relative(source, "manifest.canonical_sources")?;
            if !root.join(path).exists() {
                return Err(format!("manifest: canonical source for '{}' not found: {source}", view.id));
            }
        }
        check_relative(&view.view_data, "manifest.view_data")?;
        check_relative(&view.layout, "manifest.layout")?;
        if view.outputs.len() != 1 {
            return Err(format!("manifest: view '{}' must have exactly one drawio output", view.id));
        }
        let output = check_relative(&view.outputs[0], "manifest.outputs")?;
        if !output.starts_with("diagrams/generated") {
            return Err(format!("manifest: output for '{}' must live under diagrams/generated", view.id));
        }
        if !outputs.insert(output) {
            return Err(format!("manifest: duplicate output path for '{}'", view.id));
        }
        if view.validation.is_empty() {
            return Err(format!("manifest: view '{}' declares no validation gates", view.id));
        }
    }
    Ok(())
}

pub fn validate_view_data(view: &ViewData, root: &Path) -> Result<(), String> {
    if view.view_id.trim().is_empty() || view.title.trim().is_empty() || view.question.trim().is_empty() {
        return Err("view data: view_id, title, level and question are required".into());
    }
    if view.source_refs.is_empty() {
        return Err(format!("view '{}': at least one source_ref is required", view.view_id));
    }
    for reference in &view.source_refs {
        validate_source_ref(root, reference).map_err(|err| format!("view '{}': {err}", view.view_id))?;
    }

    let mut ids = BTreeSet::new();
    let mut container_ids = BTreeSet::new();
    for container in &view.containers {
        if container.id.trim().is_empty() || container.label.trim().is_empty() || container.kind.trim().is_empty() {
            return Err(format!("view '{}': container fields must not be empty", view.view_id));
        }
        if !ids.insert(container.id.as_str()) {
            return Err(format!("view '{}': duplicate id '{}'", view.view_id, container.id));
        }
        container_ids.insert(container.id.as_str());
    }

    let mut node_ids = BTreeSet::new();
    for node in &view.nodes {
        if node.id.trim().is_empty() || node.label.trim().is_empty() || node.source_ref.trim().is_empty() {
            return Err(format!("view '{}': node fields must not be empty", view.view_id));
        }
        if !ids.insert(node.id.as_str()) {
            return Err(format!("view '{}': duplicate id '{}'", view.view_id, node.id));
        }
        if !NODE_KINDS.contains(&node.kind.as_str()) {
            return Err(format!("view '{}': node '{}' has unsupported kind '{}'", view.view_id, node.id, node.kind));
        }
        if let Some(container) = &node.container
            && !container_ids.contains(container.as_str())
        {
            return Err(format!("view '{}': node '{}' references unknown container '{}'", view.view_id, node.id, container));
        }
        validate_source_ref(root, &node.source_ref)
            .map_err(|err| format!("view '{}': node '{}': {err}", view.view_id, node.id))?;
        for covered in &node.covers {
            let path = check_relative(covered, "node.covers")?;
            if !root.join(&path).exists() {
                return Err(format!("view '{}': node '{}' covers missing file '{}'", view.view_id, node.id, covered));
            }
        }
        node_ids.insert(node.id.as_str());
    }
    if node_ids.is_empty() {
        return Err(format!("view '{}': no nodes", view.view_id));
    }

    let mut edge_ids = BTreeSet::new();
    for edge in &view.edges {
        if edge.id.trim().is_empty() || edge.source_ref.trim().is_empty() {
            return Err(format!("view '{}': edge fields must not be empty", view.view_id));
        }
        if edge.label.trim().is_empty() && edge.kind != "composition" {
            return Err(format!(
                "view '{}': edge '{}' needs a label unless it is a composition",
                view.view_id, edge.id
            ));
        }
        if !ids.insert(edge.id.as_str()) || !edge_ids.insert(edge.id.as_str()) {
            return Err(format!("view '{}': duplicate id '{}'", view.view_id, edge.id));
        }
        if !node_ids.contains(edge.source.as_str()) {
            return Err(format!("view '{}': edge '{}' has unknown source '{}'", view.view_id, edge.id, edge.source));
        }
        if !node_ids.contains(edge.target.as_str()) {
            return Err(format!("view '{}': edge '{}' has unknown target '{}'", view.view_id, edge.id, edge.target));
        }
        if edge.source == edge.target {
            return Err(format!("view '{}': edge '{}' is a self-loop", view.view_id, edge.id));
        }
        if !EDGE_KINDS.contains(&edge.kind.as_str()) {
            return Err(format!("view '{}': edge '{}' has unsupported kind '{}'", view.view_id, edge.id, edge.kind));
        }
        validate_source_ref(root, &edge.source_ref)
            .map_err(|err| format!("view '{}': edge '{}': {err}", view.view_id, edge.id))?;
    }

    let mut excluded_ids = BTreeSet::new();
    for exclusion in &view.excluded {
        if exclusion.source_id.trim().is_empty() || exclusion.reason.trim().is_empty() {
            return Err(format!("view '{}': exclusions need source_id and reason", view.view_id));
        }
        if !excluded_ids.insert(exclusion.source_id.as_str()) {
            return Err(format!("view '{}': duplicate exclusion '{}'", view.view_id, exclusion.source_id));
        }
    }

    validate_covers(view, root)?;
    Ok(())
}

fn validate_covers(view: &ViewData, root: &Path) -> Result<(), String> {
    let has_covers = view.nodes.iter().any(|node| !node.covers.is_empty());
    if !has_covers {
        return Ok(());
    }
    let mut covered = BTreeSet::new();
    for node in &view.nodes {
        for path in &node.covers {
            if !covered.insert(path.clone()) {
                return Err(format!("view '{}': file covered twice: {path}", view.view_id));
            }
        }
    }
    let excluded: BTreeSet<&str> = view.excluded.iter().map(|item| item.source_id.as_str()).collect();
    let mut files = Vec::new();
    collect_rust_files(&root.join("src"), &root.join("src"), &mut files)?;
    for file in files {
        if !covered.contains(&file) && !excluded.contains(file.as_str()) {
            return Err(format!("view '{}': runtime module is neither covered nor excluded: {file}", view.view_id));
        }
    }
    Ok(())
}

fn collect_rust_files(root: &Path, dir: &Path, files: &mut Vec<String>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("cannot read directory entry: {err}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(root, &path, files)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            let relative = path.strip_prefix(root).map_err(|err| err.to_string())?;
            files.push(format!("src/{}", relative.display()));
        }
    }
    files.sort();
    Ok(())
}

pub fn validate_source_ref(root: &Path, reference: &str) -> Result<(), String> {
    let (path_text, anchor) = match reference.split_once('#') {
        Some((path, anchor)) => (path, Some(anchor)),
        None => (reference, None),
    };
    let relative = check_relative(path_text, "source_ref")?;
    let path = root.join(&relative);
    let text = fs::read_to_string(&path).map_err(|err| format!("source '{reference}' not readable: {err}"))?;
    if let Some(anchor) = anchor
        && !anchor.is_empty()
        && !text.contains(anchor)
    {
        return Err(format!("source anchor not found: '{reference}'"));
    }
    Ok(())
}

pub fn validate_layout(view: &ViewData, layout: &Layout) -> Result<(), String> {
    if layout.view_id != view.view_id {
        return Err(format!("layout view_id '{}' does not match '{}'", layout.view_id, view.view_id));
    }
    if layout.theme != CALM_THEME {
        return Err(format!("view '{}': unsupported theme '{}'", view.view_id, layout.theme));
    }
    if layout.page.width <= 0 || layout.page.height <= 0 {
        return Err(format!("view '{}': page size must be positive", view.view_id));
    }

    let semantic_containers: BTreeSet<&str> = view.containers.iter().map(|c| c.id.as_str()).collect();
    let layout_containers: BTreeSet<&str> = layout.containers.keys().map(String::as_str).collect();
    if semantic_containers != layout_containers {
        let missing: Vec<_> = semantic_containers.difference(&layout_containers).copied().collect();
        let extra: Vec<_> = layout_containers.difference(&semantic_containers).copied().collect();
        return Err(format!("view '{}': container layout mismatch (missing {missing:?}, extra {extra:?})", view.view_id));
    }
    for (id, geometry) in &layout.containers {
        if geometry.role != "container" {
            return Err(format!("view '{}': container '{id}' must use role container", view.view_id));
        }
        check_rect(
            view,
            &format!("container '{id}'"),
            geometry.x,
            geometry.y,
            geometry.width,
            geometry.height,
            layout.page.width,
            layout.page.height,
            50,
            layout.page.height - 50,
        )?;
    }

    let edge_ids: BTreeSet<&str> = view.edges.iter().map(|edge| edge.id.as_str()).collect();
    for (edge_id, edge_layout) in &layout.edges {
        if !edge_ids.contains(edge_id.as_str()) {
            return Err(format!("view '{}': layout references unknown edge '{edge_id}'", view.view_id));
        }
        for point in &edge_layout.waypoints {
            if point.x < 0 || point.y < 0 || point.x > layout.page.width || point.y > layout.page.height {
                return Err(format!(
                    "view '{}': edge '{edge_id}' has a waypoint outside the page",
                    view.view_id
                ));
            }
        }
    }

    let semantic_nodes: BTreeSet<&str> = view.nodes.iter().map(|n| n.id.as_str()).collect();
    let layout_nodes: BTreeSet<&str> = layout.vertices.keys().map(String::as_str).collect();
    if semantic_nodes != layout_nodes {
        let missing: Vec<_> = semantic_nodes.difference(&layout_nodes).copied().collect();
        let extra: Vec<_> = layout_nodes.difference(&semantic_nodes).copied().collect();
        return Err(format!("view '{}': vertex layout mismatch (missing {missing:?}, extra {extra:?})", view.view_id));
    }

    let container_by_id: BTreeMap<&str, &ContainerLayout> =
        layout.containers.iter().map(|(id, geometry)| (id.as_str(), geometry)).collect();
    for node in &view.nodes {
        let geometry = &layout.vertices[&node.id];
        if !ROLES.contains(&geometry.role.as_str()) || geometry.role == "container" {
            return Err(format!("view '{}': node '{}' has invalid role '{}'", view.view_id, node.id, geometry.role));
        }
        if geometry.width <= 0 || geometry.height <= 0 {
            return Err(format!("view '{}': node '{}' must have positive size", view.view_id, node.id));
        }
        if let Some(container_id) = &node.container {
            let container = container_by_id[container_id.as_str()];
            check_rect(
                view,
                &format!("node '{}'", node.id),
                geometry.x,
                geometry.y,
                geometry.width,
                geometry.height,
                container.width,
                container.height,
                0,
                container.height,
            )?;
        } else {
            check_rect(
                view,
                &format!("node '{}'", node.id),
                geometry.x,
                geometry.y,
                geometry.width,
                geometry.height,
                layout.page.width,
                layout.page.height,
                20,
                layout.page.height - 50,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn check_rect(
    view: &ViewData,
    what: &str,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    limit_width: i64,
    _limit_height: i64,
    min_y: i64,
    max_y: i64,
) -> Result<(), String> {
    if x < 0 || y < min_y || width <= 0 || height <= 0 {
        return Err(format!("view '{}': {what} has invalid geometry", view.view_id));
    }
    if x + width > limit_width || y + height > max_y {
        return Err(format!("view '{}': {what} exceeds its bounds", view.view_id));
    }
    Ok(())
}

pub fn value_to_pretty<T: Serialize>(value: &T) -> Result<String, String> {
    let text = serde_json::to_string_pretty(value).map_err(|err| err.to_string())?;
    Ok(format!("{text}\n"))
}

pub fn parse_spec(value: &Value) -> Result<ViewData, String> {
    serde_json::from_value(value.clone()).map_err(|err| format!("invalid curated spec: {err}"))
}
