use std::path::PathBuf;

use crate::domain::{CaptureDate, MediaFile};
use crate::generated::layout::{LayoutField, LayoutInput, format_field};
use crate::generated::policies::ARCHIVE_DIR_NAME;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct TemplateError(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutTemplate {
    pub raw: String,
    pub components: Vec<TemplateComponent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TemplateComponent {
    pub parts: Vec<TemplatePart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplatePart {
    Field(LayoutField),
    Literal(String),
}

const MAX_COMPONENTS: usize = 16;
const MAX_COMPONENT_CHARS: usize = 64;

/// Parses and validates a folder-layout template such as `{camera}/{year}/{date}`.
pub fn parse_template(input: &str) -> Result<LayoutTemplate, TemplateError> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(TemplateError("template must not be empty".into()));
    }
    if raw.starts_with('/') || raw.ends_with('/') {
        return Err(TemplateError(
            "template must be a relative folder path without leading or trailing '/'".into(),
        ));
    }

    let raw_components: Vec<&str> = raw.split('/').collect();
    if raw_components.len() > MAX_COMPONENTS {
        return Err(TemplateError(format!(
            "template must contain at most {MAX_COMPONENTS} folder components"
        )));
    }

    let mut components = Vec::with_capacity(raw_components.len());
    for component in raw_components {
        components.push(parse_component(component)?);
    }

    Ok(LayoutTemplate {
        raw: raw.to_string(),
        components,
    })
}

fn parse_component(component: &str) -> Result<TemplateComponent, TemplateError> {
    if component.is_empty() {
        return Err(TemplateError(
            "template must not contain empty folder components".into(),
        ));
    }
    if component.chars().count() > MAX_COMPONENT_CHARS {
        return Err(TemplateError(format!(
            "folder component '{component}' is longer than {MAX_COMPONENT_CHARS} characters"
        )));
    }
    if component.starts_with(' ') || component.ends_with(' ') {
        return Err(TemplateError(format!(
            "folder component '{component}' must not start or end with a space"
        )));
    }
    if component == "." || component == ".." {
        return Err(TemplateError(format!(
            "folder component '{component}' is not a safe relative name"
        )));
    }
    if component == ARCHIVE_DIR_NAME {
        return Err(TemplateError(format!(
            "folder component '{component}' is reserved for the staging archive"
        )));
    }

    let mut parts = Vec::new();
    let mut rest = component;

    while let Some(open) = rest.find('{') {
        push_literal(&mut parts, &rest[..open], component)?;
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            return Err(TemplateError(format!(
                "folder component '{component}' has an unclosed '{{' field token"
            )));
        };
        let token = &after_open[..close];
        if token.is_empty() {
            return Err(TemplateError(format!(
                "folder component '{component}' contains an empty '{{}}' field token"
            )));
        }
        if token.contains('{') {
            return Err(TemplateError(format!(
                "folder component '{component}' has a nested '{{' in a field token"
            )));
        }
        if !token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(TemplateError(format!(
                "field token '{{{token}}}' must contain only ASCII letters, digits, or '_'"
            )));
        }
        let Some(field) = LayoutField::from_token(token) else {
            let allowed = LayoutField::ALL
                .iter()
                .map(|field| format!("{{{}}}", field.token()))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(TemplateError(format!(
                "unknown field '{{{token}}}' (allowed fields: {allowed})"
            )));
        };
        parts.push(TemplatePart::Field(field));
        rest = &after_open[close + 1..];
    }

    push_literal(&mut parts, rest, component)?;
    Ok(TemplateComponent { parts })
}

fn push_literal(
    parts: &mut Vec<TemplatePart>,
    literal: &str,
    component: &str,
) -> Result<(), TemplateError> {
    for ch in literal.chars() {
        if ch == '}' {
            return Err(TemplateError(format!(
                "folder component '{component}' has an unmatched '}}'"
            )));
        }
        if ch == '{' {
            return Err(TemplateError(format!(
                "folder component '{component}' has an unclosed '{{'"
            )));
        }
        if !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ' ')) {
            return Err(TemplateError(format!(
                "literal character '{ch}' in '{component}' is not portable; use letters, digits, space, '_', '-', or '.'"
            )));
        }
    }
    if !literal.is_empty() {
        parts.push(TemplatePart::Literal(literal.to_string()));
    }
    Ok(())
}

/// Renders a parsed template using the generated field formatters.
///
/// `input.camera` must already be sanitized; use [`render_for`] for a
/// convenience wrapper that sanitizes the camera label.
pub fn render_template(template: &LayoutTemplate, input: &LayoutInput<'_>) -> PathBuf {
    let mut path = PathBuf::new();
    for component in &template.components {
        let mut rendered = String::new();
        for part in &component.parts {
            match part {
                TemplatePart::Field(field) => rendered.push_str(&format_field(*field, input)),
                TemplatePart::Literal(text) => rendered.push_str(text),
            }
        }
        path.push(rendered);
    }
    path
}

/// Renders a layout template for a camera label and capture date.
pub fn render_for(template: &LayoutTemplate, camera: &str, date: CaptureDate) -> PathBuf {
    let camera = sanitize_component(camera);
    let input = LayoutInput {
        camera: &camera,
        year: date.year,
        month: date.month,
        day: date.day,
    };
    render_template(template, &input)
}

/// Returns the planned relative destination (folder + original filename) for a file.
pub fn preview_relative_path(template: &LayoutTemplate, file: &MediaFile) -> PathBuf {
    render_for(template, &file.camera, file.capture_date).join(&file.file_name)
}

/// Renders a preview using representative metadata when no files are loaded.
pub fn preview_with_sample(template: &LayoutTemplate) -> String {
    let sample_date = CaptureDate {
        year: 2026,
        month: 12,
        day: 17,
    };
    render_for(template, "SONY ILCE-7C", sample_date)
        .join("DSC00001.JPG")
        .display()
        .to_string()
}

/// Sanitizes a camera label into a single portable path component.
pub fn sanitize_component(input: &str) -> String {
    let trimmed = input.trim();
    let mut out = String::new();
    let mut last_was_replacement = false;

    for ch in trimmed.chars() {
        let mapped = if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            Some(ch)
        } else if ch.is_whitespace() {
            Some('_')
        } else {
            None
        };

        match mapped {
            Some(ch) => {
                out.push(ch);
                last_was_replacement = ch == '_';
            }
            None => {
                if !last_was_replacement {
                    out.push('_');
                }
                last_was_replacement = true;
            }
        }
    }

    let trimmed_component = out.trim_matches(|c| c == '_' || c == '.');
    let mut result: String = trimmed_component.chars().take(MAX_COMPONENT_CHARS).collect();
    result = result.trim_end_matches(['_', '.']).to_string();

    if result.is_empty() {
        "Unknown".to_string()
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u8, day: u8) -> CaptureDate {
        CaptureDate::new(year, month, day).unwrap()
    }

    #[test]
    fn renders_default_layout() {
        let template = parse_template("{camera}/{year}/{date}").unwrap();
        let path = render_for(&template, "SONY ILCE-7C", date(2026, 12, 17));
        assert_eq!(path, PathBuf::from("SONY_ILCE-7C/2026/2026-12-17"));
    }

    #[test]
    fn renders_individual_fields_and_literals() {
        let template = parse_template("{camera}/{year}/{year}-{month}-{day}").unwrap();
        let path = render_for(&template, "Sony", date(2026, 2, 3));
        assert_eq!(path, PathBuf::from("Sony/2026/2026-02-03"));
    }

    #[test]
    fn supports_literal_folders() {
        let template = parse_template("Camera Imports/{year}").unwrap();
        let path = render_for(&template, "Sony", date(2026, 2, 3));
        assert_eq!(path, PathBuf::from("Camera Imports/2026"));
    }

    #[test]
    fn sanitizes_camera_components() {
        assert_eq!(sanitize_component("SONY ILCE-7C"), "SONY_ILCE-7C");
        assert_eq!(sanitize_component("  A/B:C  "), "A_B_C");
        assert_eq!(sanitize_component(".."), "Unknown");
        assert_eq!(sanitize_component("...."), "Unknown");
        assert_eq!(sanitize_component(""), "Unknown");
        assert_eq!(sanitize_component("///"), "Unknown");
        assert_eq!(sanitize_component("Unknown Camera"), "Unknown_Camera");
    }

    #[test]
    fn truncates_long_camera_components() {
        let long = "a".repeat(200);
        let sanitized = sanitize_component(&long);
        assert_eq!(sanitized.chars().count(), MAX_COMPONENT_CHARS);
    }

    #[test]
    fn rejects_unsafe_or_invalid_templates() {
        let invalid = [
            "",
            "   ",
            "/abs/{year}",
            "{year}/",
            "a//b",
            ".",
            "..",
            "a/../b",
            "a/./b",
            "{unknown}",
            "{camera",
            "camera}",
            "{year}/{month",
            "a:b/{year}",
            "bad*name/{year}",
            "a/ leading/{year}",
            "{year}/trailing /b",
            "{}",
            "{ca{m}era}",
            "{ca-mera}",
            "_archive",
            "{camera}/_archive/{date}",
        ];
        for template in invalid {
            assert!(
                parse_template(template).is_err(),
                "expected template {template:?} to be rejected"
            );
        }
    }

    #[test]
    fn rejects_templates_that_are_too_deep_or_long() {
        let deep = vec!["{year}"; MAX_COMPONENTS + 1].join("/");
        assert!(parse_template(&deep).is_err());
        let long = format!("{}/{{year}}", "a".repeat(MAX_COMPONENT_CHARS + 1));
        assert!(parse_template(&long).is_err());
    }
}
