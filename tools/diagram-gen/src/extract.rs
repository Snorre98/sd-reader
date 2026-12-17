use std::collections::BTreeSet;
use std::path::Path;

use mde_gen::metamodel::{AttributeDef, Metamodel};
use mde_gen::parser::Model;

use crate::model::{
    Container, Edge, Exclusion, Manifest, ManifestView, Node, ViewData, load_view_data,
};

pub fn extract_all(root: &Path, manifest: &Manifest) -> Result<Vec<(ManifestView, ViewData)>, String> {
    let needs_models = manifest
        .views
        .iter()
        .any(|view| matches!(view.extractor.as_str(), "m2_metamodel" | "m1_intake"));
    let parsed = if needs_models {
        let metamodel_path = root.join("mde/metamodel/intake.toml");
        let model_path = root.join("mde/models/sd-reader.intake");
        Some(
            mde_gen::parse_and_validate(&metamodel_path, &model_path)
                .map_err(|err| format!("cannot validate M2/M1 model: {err}"))?,
        )
    } else {
        None
    };

    let mut views = Vec::new();
    for entry in &manifest.views {
        let data = match entry.extractor.as_str() {
            "curated_spec" => {
                let spec_path = root.join(entry.spec.as_deref().ok_or_else(|| {
                    format!("view '{}': curated view has no spec", entry.id)
                })?);
                let spec = load_view_data(&spec_path)?;
                verify_metadata(entry, &spec)?;
                spec
            }
            "m2_metamodel" => {
                let (metamodel, _) = parsed.as_ref().ok_or_else(|| "metamodel was not loaded".to_string())?;
                m2_view(entry, metamodel)
            }
            "m1_intake" => {
                let (_, model) = parsed.as_ref().ok_or_else(|| "model was not loaded".to_string())?;
                m1_view(entry, model)
            }
            other => return Err(format!("view '{}': unknown extractor '{other}'", entry.id)),
        };
        views.push((entry.clone(), data));
    }
    Ok(views)
}

fn verify_metadata(entry: &ManifestView, data: &ViewData) -> Result<(), String> {
    if data.view_id != entry.id
        || data.title != entry.title
        || data.level != entry.level
        || data.question != entry.question
    {
        return Err(format!(
            "view '{}': curated spec metadata does not match diagrams/manifest.json",
            entry.id
        ));
    }
    Ok(())
}

fn base_view(entry: &ManifestView, source_refs: Vec<&str>) -> ViewData {
    ViewData {
        view_id: entry.id.clone(),
        title: entry.title.clone(),
        level: entry.level.clone(),
        question: entry.question.clone(),
        source_refs: source_refs.into_iter().map(str::to_string).collect(),
        notes: Vec::new(),
        containers: Vec::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        excluded: Vec::new(),
    }
}

fn node(
    id: String,
    kind: &str,
    label: String,
    stereotype: Option<&str>,
    details: Vec<String>,
    container: Option<String>,
    source_ref: &str,
) -> Node {
    Node {
        id,
        kind: kind.to_string(),
        label,
        stereotype: stereotype.map(str::to_string),
        details,
        constraints: Vec::new(),
        covers: Vec::new(),
        container,
        source_ref: source_ref.to_string(),
    }
}

fn edge(id: String, source: &str, target: &str, kind: &str, label: &str, source_ref: &str) -> Edge {
    Edge {
        id,
        source: source.to_string(),
        target: target.to_string(),
        kind: kind.to_string(),
        label: label.to_string(),
        source_ref: source_ref.to_string(),
    }
}

fn attribute_detail(attribute: &AttributeDef) -> String {
    let target = attribute
        .item_enum
        .as_deref()
        .or(attribute.references.as_deref());
    if attribute.ty == "list" {
        let min = attribute.min_items.unwrap_or(0);
        format!(
            "{}: {} [{}..*]",
            attribute.name,
            target.unwrap_or("item"),
            min
        )
    } else if let Some(target) = target {
        let multiplicity = if attribute.required { "1" } else { "0..1" };
        format!("{}: {} [{}]", attribute.name, target, multiplicity)
    } else {
        let multiplicity = if attribute.required { "1" } else { "0..1" };
        format!("{}: {} [{}]", attribute.name, attribute.ty, multiplicity)
    }
}

fn multiplicity_suffix(attribute: &AttributeDef) -> String {
    if attribute.ty == "list" {
        format!("{}..*", attribute.min_items.unwrap_or(0))
    } else if attribute.required {
        "1".to_string()
    } else {
        "0..1".to_string()
    }
}

fn m2_view(entry: &ManifestView, metamodel: &Metamodel) -> ViewData {
    let mut view = base_view(entry, vec!["mde/metamodel/intake.toml", "mde/README.md#M2 summary"]);
    view.notes.push(
        "Layout -> LayoutField is a documented projection of the template attribute; it is not a typed M2 reference.".into(),
    );
    view.containers.push(Container {
        id: "pkg:intake".into(),
        label: format!("package {} (version {})", metamodel.metamodel, metamodel.version),
        kind: "package".into(),
    });

    let mut concept_names = BTreeSet::new();
    let mut enum_names = BTreeSet::new();
    for concept in &metamodel.concepts {
        concept_names.insert(concept.name.as_str());
    }
    for enum_def in &metamodel.enums {
        enum_names.insert(enum_def.name.as_str());
    }

    for concept in &metamodel.concepts {
        let mut item = node(
            format!("m2:concept:{}", concept.name),
            "concept",
            concept.name.clone(),
            Some("«concept»"),
            concept.attributes.iter().map(attribute_detail).collect(),
            Some("pkg:intake".into()),
            &format!("mde/metamodel/intake.toml#name = \"{}\"", concept.name),
        );
        item.constraints = concept.constraints.clone();
        view.nodes.push(item);
    }
    for enum_def in &metamodel.enums {
        let details = enum_def
            .values
            .iter()
            .map(|value| match (&value.formatter, &value.value_type) {
                (Some(formatter), _) => format!("{} -> {}", value.name, formatter),
                (_, Some(value_type)) => format!("{}: {}", value.name, value_type),
                _ => value.name.clone(),
            })
            .collect();
        view.nodes.push(node(
            format!("m2:enum:{}", enum_def.name),
            "enum",
            enum_def.name.clone(),
            Some("«enum»"),
            details,
            Some("pkg:intake".into()),
            &format!("mde/metamodel/intake.toml#name = \"{}\"", enum_def.name),
        ));
    }

    for concept in &metamodel.concepts {
        let source = format!("m2:concept:{}", concept.name);
        for target in &concept.contains {
            let target_id = concept
                .contains
                .iter()
                .position(|item| item == target)
                .map(|_| target.clone())
                .unwrap_or_default();
            let target_node = if concept_names.contains(target_id.as_str()) {
                format!("m2:concept:{target_id}")
            } else {
                format!("m2:enum:{target_id}")
            };
            view.edges.push(edge(
                format!("e:m2:{}-contains-{target_id}", concept.name),
                &source,
                &target_node,
                "composition",
                "",
                &format!("mde/metamodel/intake.toml#{target_id}"),
            ));
        }
        for attribute in &concept.attributes {
            let target = attribute
                .item_enum
                .as_deref()
                .or(attribute.references.as_deref())
                .or_else(|| enum_names.get(attribute.ty.as_str()).copied());
            let Some(target) = target else { continue };
            let target_node = if enum_names.contains(target) {
                format!("m2:enum:{target}")
            } else if concept_names.contains(target) {
                format!("m2:concept:{target}")
            } else {
                continue;
            };
            let label = format!("{} [{}]", attribute.name, multiplicity_suffix(attribute));
            view.edges.push(edge(
                format!("e:m2:{}-{}-{}", concept.name, target, attribute.name),
                &source,
                &target_node,
                "association",
                &label,
                &format!("mde/metamodel/intake.toml#{}", attribute.name),
            ));
        }
    }

    view.edges.push(edge(
        "e:m2:Layout-LayoutField-template".into(),
        "m2:concept:Layout",
        "m2:enum:LayoutField",
        "association",
        "template fields",
        "mde/README.md#LayoutField",
    ));

    view.excluded.push(Exclusion {
        source_id: "m2:constraints".into(),
        reason: "Named constraints are stored in view data and enforced by mde-gen; omitted from class boxes to keep them legible.".into(),
    });
    view.excluded.push(Exclusion {
        source_id: "m2:Phase".into(),
        reason: "Workflow phases are constrained identifier values, not a separate M2 concept.".into(),
    });
    view
}

fn m1_view(entry: &ManifestView, model: &Model) -> ViewData {
    let mut view = base_view(entry, vec!["mde/models/sd-reader.intake", "mde/metamodel/intake.toml"]);
    let package = model.package.clone().unwrap_or_else(|| "sd_reader".into());
    let root_id = format!("m1:{package}");
    let root_source = format!("mde/models/sd-reader.intake#package {package}");
    let package_container = format!("m1:package:{package}");

    view.containers.push(Container {
        id: package_container.clone(),
        label: format!("package {package}"),
        kind: "package".into(),
    });
    view.nodes.push(node(
        root_id.clone(),
        "instance",
        package.clone(),
        Some("«IntakeModel»"),
        vec![format!("package {package}")],
        Some(package_container.clone()),
        &root_source,
    ));

    let mut root_children: Vec<(String, String)> = Vec::new();
    for media in &model.media_kinds {
        let id = format!("m1:{package}/media/{}", media.name);
        let anchor = format!("media {}", media.name);
        view.nodes.push(node(
            id.clone(),
            "instance",
            media.name.clone(),
            Some("«MediaKind»"),
            vec![format!("extensions: {}", media.extensions.join(", "))],
            Some(package_container.clone()),
            &format!("mde/models/sd-reader.intake#{anchor}"),
        ));
        root_children.push((id, anchor));
    }

    if let Some(metadata) = &model.metadata {
        let id = format!("m1:{package}/metadata");
        let mut details = Vec::new();
        if let Some(sources) = &metadata.camera_sources {
            let separator = metadata.camera_separator.clone().unwrap_or_default();
            let fallback = metadata.camera_fallback.clone().unwrap_or_default();
            details.push(format!(
                "camera: combine {} · sep \"{separator}\" · fallback \"{fallback}\"",
                sources.join(", ")
            ));
        }
        if let Some(sources) = &metadata.capture_date_sources {
            details.push(format!("capture_date: priority {}", sources.join(" > ")));
        }
        view.nodes.push(node(
            id.clone(),
            "instance",
            "MetadataPolicy".into(),
            Some("«MetadataPolicy»"),
            details,
            Some(package_container.clone()),
            "mde/models/sd-reader.intake#metadata {",
        ));
        root_children.push((id, "metadata {".into()));
    }

    for layout in &model.layouts {
        let id = format!("m1:{package}/layout/{}", layout.name);
        let anchor = format!("layout {}", layout.name);
        view.nodes.push(node(
            id.clone(),
            "instance",
            layout.name.clone(),
            Some("«Layout»"),
            vec![format!("template = \"{}\"", layout.template)],
            Some(package_container.clone()),
            &format!("mde/models/sd-reader.intake#{anchor}"),
        ));
        root_children.push((id, anchor));
    }

    if let Some(defaults) = &model.defaults {
        let id = format!("m1:{package}/defaults");
        let details = vec![
            format!("destination: {}", defaults.destination.clone().unwrap_or_default()),
            format!("layout: {}", defaults.layout.clone().unwrap_or_default()),
            format!(
                "conflict_policy: {}",
                defaults.conflict_policy.clone().unwrap_or_default()
            ),
            format!("delete_mode: {}", defaults.delete_mode.clone().unwrap_or_default()),
            format!("archive_dir: \"{}\"", defaults.archive_dir.clone().unwrap_or_default()),
        ];
        view.nodes.push(node(
            id.clone(),
            "instance",
            "Defaults".into(),
            Some("«Defaults»"),
            details,
            Some(package_container.clone()),
            "mde/models/sd-reader.intake#defaults {",
        ));
        root_children.push((id.clone(), "defaults {".into()));

        if let Some(layout_name) = &defaults.layout {
            let target = format!("m1:{package}/layout/{layout_name}");
            if view.nodes.iter().any(|node| node.id == target) {
                view.edges.push(edge(
                    format!("e:m1:{package}-defaults-layout"),
                    &id,
                    &target,
                    "association",
                    "layout reference",
                    &format!("mde/models/sd-reader.intake#layout {layout_name};"),
                ));
            }
        }
    }

    if let Some(workflow) = &model.workflow {
        let id = format!("m1:{package}/workflow/{}", workflow.name);
        let details = vec![
            format!("initial: {}", workflow.initial.clone().unwrap_or_default()),
            format!("phases: {}", workflow.phases.join(", ")),
            format!("transitions: {} event rules (see mde/README.md)", workflow.transitions.len()),
        ];
        view.nodes.push(node(
            id.clone(),
            "instance",
            workflow.name.clone(),
            Some("«Workflow»"),
            details,
            Some(package_container.clone()),
            &format!("mde/models/sd-reader.intake#workflow {}", workflow.name),
        ));
        root_children.push((id, format!("workflow {}", workflow.name)));
    }

    for (child, anchor) in root_children {
        view.edges.push(edge(
            format!("e:m1:{package}-contains-{}", child.rsplit('/').next().unwrap_or(&child)),
            &root_id,
            &child,
            "composition",
            "",
            &format!("mde/models/sd-reader.intake#{anchor}"),
        ));
    }

    view.excluded.push(Exclusion {
        source_id: "m1:workflow/transitions".into(),
        reason: "Individual workflow transitions are behaviour detail shown in mde/README.md; this view is the M1 configuration overview.".into(),
    });
    view
}
