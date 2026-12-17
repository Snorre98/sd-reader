use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use crate::metamodel::{AttributeDef, Metamodel};
use crate::parser::{Model, WorkflowDef};

/// A validation problem tied to a stable diagnostic code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone)]
enum AttrValue {
    Scalar(String),
    List(Vec<String>),
}

#[derive(Debug, Clone)]
struct Instance {
    concept: &'static str,
    path: String,
    attrs: Vec<(&'static str, AttrValue)>,
}

const REQUIRED_CONCEPTS: &[&str] = &[
    "IntakeModel",
    "MediaKind",
    "MetadataPolicy",
    "Layout",
    "Defaults",
    "Workflow",
    "Transition",
];

const REQUIRED_ENUMS: &[&str] = &[
    "FactKind",
    "ConflictPolicy",
    "DeleteMode",
    "Destination",
    "LayoutField",
];

/// Validates an M1 model against an M2 metamodel.
///
/// The check has two layers:
/// 1. metamodel-driven conformance (concepts, required attributes, list
///    cardinalities, enum values);
/// 2. named domain constraints from the M2 `constraints` lists.
pub fn validate(model: &Model, meta: &Metamodel) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for concept in REQUIRED_CONCEPTS {
        if meta.concept(concept).is_none() {
            diagnostics.push(Diagnostic::new(
                "metamodel/missing-concept",
                format!("metamodel is missing concept '{concept}'"),
            ));
        }
    }
    for enum_name in REQUIRED_ENUMS {
        if meta.enum_def(enum_name).is_none() {
            diagnostics.push(Diagnostic::new(
                "metamodel/missing-enum",
                format!("metamodel is missing enum '{enum_name}'"),
            ));
        }
    }

    for instance in build_instances(model) {
        validate_instance(meta, &instance, &mut diagnostics);
    }

    check_presence(model, &mut diagnostics);
    check_media_kinds(model, &mut diagnostics);
    check_metadata(model, meta, &mut diagnostics);
    check_layouts(model, meta, &mut diagnostics);
    check_defaults(model, &mut diagnostics);
    check_workflow(model, &mut diagnostics);

    diagnostics
}

fn build_instances(model: &Model) -> Vec<Instance> {
    let mut instances = Vec::new();

    if let Some(package) = &model.package {
        instances.push(Instance {
            concept: "IntakeModel",
            path: "application".into(),
            attrs: vec![("package", AttrValue::Scalar(package.clone()))],
        });
    }

    for kind in &model.media_kinds {
        instances.push(Instance {
            concept: "MediaKind",
            path: format!("media {}", kind.name),
            attrs: vec![
                ("name", AttrValue::Scalar(kind.name.clone())),
                ("extensions", AttrValue::List(kind.extensions.clone())),
            ],
        });
    }

    if let Some(metadata) = &model.metadata {
        let mut attrs = Vec::new();
        if let Some(value) = &metadata.camera_sources {
            attrs.push(("camera_sources", AttrValue::List(value.clone())));
        }
        if let Some(value) = &metadata.camera_separator {
            attrs.push(("camera_separator", AttrValue::Scalar(value.clone())));
        }
        if let Some(value) = &metadata.camera_fallback {
            attrs.push(("camera_fallback", AttrValue::Scalar(value.clone())));
        }
        if let Some(value) = &metadata.capture_date_sources {
            attrs.push(("capture_date_sources", AttrValue::List(value.clone())));
        }
        instances.push(Instance {
            concept: "MetadataPolicy",
            path: "metadata".into(),
            attrs,
        });
    }

    for layout in &model.layouts {
        instances.push(Instance {
            concept: "Layout",
            path: format!("layout {}", layout.name),
            attrs: vec![
                ("name", AttrValue::Scalar(layout.name.clone())),
                ("template", AttrValue::Scalar(layout.template.clone())),
            ],
        });
    }

    if let Some(defaults) = &model.defaults {
        let mut attrs = Vec::new();
        if let Some(value) = &defaults.destination {
            attrs.push(("destination", AttrValue::Scalar(value.clone())));
        }
        if let Some(value) = &defaults.layout {
            attrs.push(("layout", AttrValue::Scalar(value.clone())));
        }
        if let Some(value) = &defaults.conflict_policy {
            attrs.push(("conflict_policy", AttrValue::Scalar(value.clone())));
        }
        if let Some(value) = &defaults.delete_mode {
            attrs.push(("delete_mode", AttrValue::Scalar(value.clone())));
        }
        if let Some(value) = &defaults.archive_dir {
            attrs.push(("archive_dir", AttrValue::Scalar(value.clone())));
        }
        instances.push(Instance {
            concept: "Defaults",
            path: "defaults".into(),
            attrs,
        });
    }

    if let Some(workflow) = &model.workflow {
        let mut attrs = vec![
            ("name", AttrValue::Scalar(workflow.name.clone())),
            ("phases", AttrValue::List(workflow.phases.clone())),
        ];
        if let Some(initial) = &workflow.initial {
            attrs.push(("initial", AttrValue::Scalar(initial.clone())));
        }
        instances.push(Instance {
            concept: "Workflow",
            path: format!("workflow {}", workflow.name),
            attrs,
        });

        for transition in &workflow.transitions {
            instances.push(Instance {
                concept: "Transition",
                path: format!("transition {}", transition.event),
                attrs: vec![
                    ("event", AttrValue::Scalar(transition.event.clone())),
                    ("from", AttrValue::List(transition.from.clone())),
                    ("to", AttrValue::Scalar(transition.to.clone())),
                ],
            });
        }
    }

    instances
}

fn validate_instance(meta: &Metamodel, instance: &Instance, diagnostics: &mut Vec<Diagnostic>) {
    let Some(concept) = meta.concept(instance.concept) else {
        diagnostics.push(Diagnostic::new(
            "conformance/unknown-concept",
            format!(
                "{}: concept '{}' is not defined in the metamodel",
                instance.path, instance.concept
            ),
        ));
        return;
    };

    for attr_def in &concept.attributes {
        let present = instance
            .attrs
            .iter()
            .any(|(name, _)| *name == attr_def.name);
        if attr_def.required && !present {
            diagnostics.push(Diagnostic::new(
                "conformance/missing-attribute",
                format!(
                    "{}: concept '{}' requires attribute '{}'",
                    instance.path, instance.concept, attr_def.name
                ),
            ));
        }
    }

    for (name, value) in &instance.attrs {
        let Some(attr_def) = concept.attributes.iter().find(|a| a.name == *name) else {
            diagnostics.push(Diagnostic::new(
                "conformance/unknown-attribute",
                format!(
                    "{}: attribute '{}' is not declared for concept '{}'",
                    instance.path, name, instance.concept
                ),
            ));
            continue;
        };

        let enum_type = meta.enum_def(&attr_def.ty);
        if enum_type.is_none() && is_scalar_type(attr_def) {
            // Scalar types carry no further structural constraint.
        } else if enum_type.is_none() && !is_list_type(attr_def) {
            diagnostics.push(Diagnostic::new(
                "conformance/unknown-attribute-type",
                format!(
                    "{}: attribute '{}' has metamodel type '{}' that is neither scalar nor enum",
                    instance.path, name, attr_def.ty
                ),
            ));
        }

        match value {
            AttrValue::Scalar(found) => {
                if let Some(enum_def) = enum_type
                    && !enum_def.values.iter().any(|v| v.name == *found)
                {
                    let allowed = enum_def
                        .values
                        .iter()
                        .map(|v| v.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    diagnostics.push(Diagnostic::new(
                        "conformance/invalid-enum",
                        format!(
                            "{}: '{}' is not a valid {} for attribute '{}' (allowed: {})",
                            instance.path, found, enum_def.name, name, allowed
                        ),
                    ));
                }
            }
            AttrValue::List(items) => {
                if !is_list_type(attr_def) {
                    diagnostics.push(Diagnostic::new(
                        "conformance/type-mismatch",
                        format!(
                            "{}: attribute '{}' is declared as '{}' but has a list value",
                            instance.path, name, attr_def.ty
                        ),
                    ));
                }
                if let Some(min_items) = attr_def.min_items
                    && items.len() < min_items
                {
                    diagnostics.push(Diagnostic::new(
                        "conformance/min-items",
                        format!(
                            "{}: attribute '{}' requires at least {} item(s), found {}",
                            instance.path,
                            name,
                            min_items,
                            items.len()
                        ),
                    ));
                }
                if let Some(item_enum) = &attr_def.item_enum
                    && let Some(enum_def) = meta.enum_def(item_enum)
                {
                    for item in items {
                        if !enum_def.values.iter().any(|v| v.name == *item) {
                            let allowed = enum_def
                                .values
                                .iter()
                                .map(|v| v.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            diagnostics.push(Diagnostic::new(
                                "conformance/invalid-enum-item",
                                format!(
                                    "{}: '{}' in attribute '{}' is not a valid {} item (allowed: {})",
                                    instance.path, item, name, item_enum, allowed
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }
}

fn is_scalar_type(attr: &AttributeDef) -> bool {
    matches!(
        attr.ty.as_str(),
        "identifier" | "string" | "template" | "reference"
    )
}

fn is_list_type(attr: &AttributeDef) -> bool {
    attr.ty == "list"
}

fn check_presence(model: &Model, diagnostics: &mut Vec<Diagnostic>) {
    if model.package.is_none() {
        diagnostics.push(Diagnostic::new(
            "model/missing-package",
            "model must declare exactly one 'package'",
        ));
    }
    if model.media_kinds.is_empty() {
        diagnostics.push(Diagnostic::new(
            "model/no-media-kinds",
            "model must declare at least one media kind",
        ));
    }
    if model.metadata.is_none() {
        diagnostics.push(Diagnostic::new(
            "model/missing-metadata",
            "model must declare exactly one 'metadata' block",
        ));
    }
    if model.layouts.is_empty() {
        diagnostics.push(Diagnostic::new(
            "model/no-layouts",
            "model must declare at least one layout",
        ));
    }
    if model.defaults.is_none() {
        diagnostics.push(Diagnostic::new(
            "model/missing-defaults",
            "model must declare exactly one 'defaults' block",
        ));
    }
    if model.workflow.is_none() {
        diagnostics.push(Diagnostic::new(
            "model/missing-workflow",
            "model must declare exactly one 'workflow' block",
        ));
    }
}

fn check_media_kinds(model: &Model, diagnostics: &mut Vec<Diagnostic>) {
    let mut kind_names = BTreeSet::new();
    let mut extension_owner: BTreeMap<String, String> = BTreeMap::new();

    for kind in &model.media_kinds {
        if !kind_names.insert(kind.name.as_str()) {
            diagnostics.push(Diagnostic::new(
                "media/duplicate-kind",
                format!("media kind '{}' is declared more than once", kind.name),
            ));
        }

        for extension in &kind.extensions {
            if extension.is_empty()
                || !extension.chars().all(|c| c.is_ascii_alphanumeric())
            {
                diagnostics.push(Diagnostic::new(
                    "media/invalid-extension",
                    format!(
                        "media '{}': extension {:?} must be non-empty ASCII letters/digits without a dot or path",
                        kind.name, extension
                    ),
                ));
                continue;
            }
            let normalized = extension.to_ascii_lowercase();
            if let Some(owner) = extension_owner.get(&normalized) {
                diagnostics.push(Diagnostic::new(
                    "media/duplicate-extension",
                    format!(
                        "media '{}': extension '{}' is already declared by media kind '{}'",
                        kind.name, normalized, owner
                    ),
                ));
            } else {
                extension_owner.insert(normalized, kind.name.clone());
            }
        }
    }
}

fn check_metadata(model: &Model, meta: &Metamodel, diagnostics: &mut Vec<Diagnostic>) {
    let Some(metadata) = &model.metadata else {
        return;
    };

    if let Some(sources) = &metadata.camera_sources {
        check_fact_sources(
            "camera",
            "string",
            sources,
            meta,
            diagnostics,
            "metadata/camera-fact-not-string",
        );
    }
    if let Some(sources) = &metadata.capture_date_sources {
        check_fact_sources(
            "capture_date",
            "date",
            sources,
            meta,
            diagnostics,
            "metadata/date-fact-not-date",
        );
    }

    if let Some(separator) = &metadata.camera_separator
        && (separator.is_empty()
            || separator
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '{' | '}')))
    {
        diagnostics.push(Diagnostic::new(
            "metadata/invalid-separator",
            "camera separator must be non-empty and must not contain control characters or / \\ : { }",
        ));
    }

    if let Some(fallback) = &metadata.camera_fallback {
        if fallback.trim().is_empty() {
            diagnostics.push(Diagnostic::new(
                "metadata/empty-fallback",
                "camera fallback must not be empty",
            ));
        }
        if fallback.chars().any(char::is_control) {
            diagnostics.push(Diagnostic::new(
                "metadata/invalid-fallback",
                "camera fallback must not contain control characters",
            ));
        }
    }
}

fn check_fact_sources(
    field: &str,
    expected_type: &str,
    sources: &[String],
    meta: &Metamodel,
    diagnostics: &mut Vec<Diagnostic>,
    wrong_type_code: &str,
) {
    let mut seen = BTreeSet::new();
    for source in sources {
        if !seen.insert(source.as_str()) {
            diagnostics.push(Diagnostic::new(
                "metadata/duplicate-fact-source",
                format!("{field}: fact '{source}' is listed more than once"),
            ));
            continue;
        }
        let Some(fact) = meta.enum_value("FactKind", source) else {
            // Unknown facts are reported by metamodel conformance above.
            continue;
        };
        if fact.value_type.as_deref() != Some(expected_type) {
            diagnostics.push(Diagnostic::new(
                wrong_type_code,
                format!(
                    "{field}: fact '{source}' has type '{}', expected '{expected_type}'",
                    fact.value_type.as_deref().unwrap_or("unspecified")
                ),
            ));
        }
    }
}

fn check_layouts(model: &Model, meta: &Metamodel, diagnostics: &mut Vec<Diagnostic>) {
    let allowed_fields: Vec<&str> = meta
        .enum_def("LayoutField")
        .map(|e| e.values.iter().map(|v| v.name.as_str()).collect())
        .unwrap_or_default();

    let mut layout_names = BTreeSet::new();
    for layout in &model.layouts {
        if !layout_names.insert(layout.name.as_str()) {
            diagnostics.push(Diagnostic::new(
                "layout/duplicate-name",
                format!("layout '{}' is declared more than once", layout.name),
            ));
        }
        if let Err(reason) = validate_layout_template(&layout.template, &allowed_fields) {
            diagnostics.push(Diagnostic::new(
                "layout/invalid-template",
                format!("layout '{}': {reason}", layout.name),
            ));
        }
    }
}

fn check_defaults(model: &Model, diagnostics: &mut Vec<Diagnostic>) {
    let Some(defaults) = &model.defaults else {
        return;
    };
    if let Some(layout_name) = &defaults.layout
        && !model.layouts.iter().any(|l| l.name == *layout_name)
    {
        diagnostics.push(Diagnostic::new(
            "defaults/unknown-layout",
            format!(
                "defaults.layout references '{}', but no such layout is declared",
                layout_name
            ),
        ));
    }

    if let Some(archive_dir) = &defaults.archive_dir {
        if let Err(reason) = validate_archive_dir_name(archive_dir) {
            diagnostics.push(Diagnostic::new(
                "defaults/invalid-archive-dir",
                format!("defaults.archive_dir: {reason}"),
            ));
        } else {
            for layout in &model.layouts {
                let has_literal_component = layout
                    .template
                    .trim()
                    .split('/')
                    .any(|component| !component.contains('{') && component == archive_dir);
                if has_literal_component {
                    diagnostics.push(Diagnostic::new(
                        "defaults/archive-dir-collides-with-layout",
                        format!(
                            "defaults.archive_dir '{}' is used as a literal component in layout '{}'",
                            archive_dir, layout.name
                        ),
                    ));
                }
            }
        }
    }
}

fn validate_archive_dir_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("staging folder name must not be empty".into());
    }
    if name.trim() != name {
        return Err("staging folder name must not start or end with whitespace".into());
    }
    if name.chars().count() > 64 {
        return Err("staging folder name must be at most 64 characters".into());
    }
    if name == "." || name == ".." {
        return Err("staging folder name must be a safe folder component".into());
    }
    for ch in name.chars() {
        if !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ' ')) {
            return Err(format!(
                "literal character '{ch}' is not portable; use letters, digits, space, '_', '-', or '.'"
            ));
        }
    }
    Ok(())
}

fn check_workflow(model: &Model, diagnostics: &mut Vec<Diagnostic>) {
    let Some(workflow) = &model.workflow else {
        return;
    };
    check_workflow_def(workflow, diagnostics);
}

fn check_workflow_def(workflow: &WorkflowDef, diagnostics: &mut Vec<Diagnostic>) {
    let mut phases = BTreeSet::new();
    for phase in &workflow.phases {
        if !phases.insert(phase.as_str()) {
            diagnostics.push(Diagnostic::new(
                "workflow/duplicate-phase",
                format!("phase '{phase}' is declared more than once"),
            ));
        }
    }

    if workflow.initial.is_none() {
        diagnostics.push(Diagnostic::new(
            "workflow/missing-initial",
            "workflow must declare an initial phase",
        ));
    }

    if let Some(initial) = &workflow.initial
        && !phases.contains(initial.as_str())
    {
        diagnostics.push(Diagnostic::new(
            "workflow/unknown-initial",
            format!("initial phase '{initial}' is not declared in the phase list"),
        ));
    }

    if workflow.transitions.is_empty() {
        diagnostics.push(Diagnostic::new(
            "workflow/no-transitions",
            "workflow must declare at least one transition",
        ));
    }

    let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for transition in &workflow.transitions {
        for source in &transition.from {
            if phases.contains(source.as_str())
                && !seen_pairs.insert((transition.event.clone(), source.clone()))
            {
                diagnostics.push(Diagnostic::new(
                    "workflow/duplicate-transition",
                    format!(
                        "transition '{}' from '{}' is declared more than once",
                        transition.event, source
                    ),
                ));
            }
            if !phases.contains(source.as_str()) {
                diagnostics.push(Diagnostic::new(
                    "workflow/unknown-phase",
                    format!(
                        "transition '{}' references undeclared source phase '{}'",
                        transition.event, source
                    ),
                ));
            }
        }
        if !phases.contains(transition.to.as_str()) {
            diagnostics.push(Diagnostic::new(
                "workflow/unknown-phase",
                format!(
                    "transition '{}' targets undeclared phase '{}'",
                    transition.event, transition.to
                ),
            ));
        }
    }

    // Reachability starts from a valid, declared initial phase.
    let Some(initial) = &workflow.initial else {
        return;
    };
    if !phases.contains(initial.as_str()) {
        return;
    }

    let mut adjacency: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for transition in &workflow.transitions {
        if phases.contains(transition.to.as_str()) {
            for source in &transition.from {
                if phases.contains(source.as_str()) {
                    adjacency
                        .entry(source.as_str())
                        .or_default()
                        .push(transition.to.as_str());
                }
            }
        }
    }

    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(initial.as_str());
    queue.push_back(initial.as_str());
    while let Some(phase) = queue.pop_front() {
        if let Some(next_phases) = adjacency.get(phase) {
            for next in next_phases {
                if visited.insert(next) {
                    queue.push_back(next);
                }
            }
        }
    }

    for phase in &workflow.phases {
        if !visited.contains(phase.as_str()) {
            diagnostics.push(Diagnostic::new(
                "workflow/unreachable-phase",
                format!("phase '{phase}' is not reachable from initial phase '{initial}'"),
            ));
        }
    }
}

/// Validates a folder-layout template. This mirrors the runtime template
/// parser in `src/layout.rs` so that invalid models never reach generation.
pub fn validate_layout_template(template: &str, allowed_fields: &[&str]) -> Result<(), String> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Err("template must not be empty".into());
    }
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return Err("template must be a relative folder path without leading or trailing '/'".into());
    }

    let components: Vec<&str> = trimmed.split('/').collect();
    if components.len() > 16 {
        return Err("template must contain at most 16 folder components".into());
    }

    for component in components {
        if component.is_empty() {
            return Err("template must not contain empty folder components".into());
        }
        if component.chars().count() > 64 {
            return Err(format!(
                "folder component '{component}' is longer than 64 characters"
            ));
        }
        if component.starts_with(' ') || component.ends_with(' ') {
            return Err(format!(
                "folder component '{component}' must not start or end with a space"
            ));
        }
        if component == "." || component == ".." {
            return Err(format!(
                "folder component '{component}' is not a safe relative name"
            ));
        }

        let mut rest = component;
        while let Some(open) = rest.find('{') {
            // Validate the literal part before the token.
            validate_literal(&rest[..open])?;
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('}') else {
                return Err(format!(
                    "folder component '{component}' has an unclosed '{{' field token"
                ));
            };
            let token = &after_open[..close];
            if token.is_empty() {
                return Err(format!(
                    "folder component '{component}' contains an empty '{{}}' field token"
                ));
            }
            if token.contains('{') {
                return Err(format!(
                    "folder component '{component}' has a nested '{{' in a field token"
                ));
            }
            if !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(format!(
                    "field token '{{{token}}}' must contain only ASCII letters, digits, or '_'"
                ));
            }
            if !allowed_fields.contains(&token) {
                let allowed = allowed_fields.join(", ");
                return Err(format!(
                    "unknown field '{{{token}}}' (allowed fields: {allowed})"
                ));
            }
            rest = &after_open[close + 1..];
        }
        validate_literal(rest)?;
        if rest.contains('}') {
            return Err(format!(
                "folder component '{component}' has an unmatched '}}'"
            ));
        }
        // Unmatched '}' anywhere before/after tokens is caught by validate_literal.
    }

    Ok(())
}

fn validate_literal(literal: &str) -> Result<(), String> {
    for ch in literal.chars() {
        if ch == '}' {
            return Err("template contains an unmatched '}'".into());
        }
        if ch == '{' {
            return Err("template contains an unclosed '{'".into());
        }
        if !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ' ')) {
            return Err(format!(
                "literal character '{ch}' is not portable; use letters, digits, space, '_', '-', or '.'"
            ));
        }
    }
    Ok(())
}
