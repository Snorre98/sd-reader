use std::collections::BTreeSet;

use serde::Deserialize;

use crate::MdeError;

/// M2 metamodel definition loaded from `mde/metamodel/intake.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct Metamodel {
    pub metamodel: String,
    pub version: u32,
    #[serde(default, rename = "concept")]
    pub concepts: Vec<ConceptDef>,
    #[serde(default, rename = "enum")]
    pub enums: Vec<EnumDef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConceptDef {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub attributes: Vec<AttributeDef>,
    #[serde(default)]
    pub contains: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AttributeDef {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub min_items: Option<usize>,
    #[serde(default)]
    pub item_enum: Option<String>,
    #[serde(default)]
    pub references: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EnumDef {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub values: Vec<EnumValueDef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EnumValueDef {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub formatter: Option<String>,
    #[serde(default)]
    pub value_type: Option<String>,
}

const SCALAR_TYPES: &[&str] = &["identifier", "string", "template", "reference", "list"];

impl Metamodel {
    /// Parses an M2 metamodel and checks that it is internally consistent.
    pub fn load(source: &str) -> Result<Self, MdeError> {
        let meta: Metamodel = toml::from_str(source)
            .map_err(|err| MdeError::Metamodel(format!("cannot parse TOML: {err}")))?;
        meta.check_consistency()?;
        Ok(meta)
    }

    fn check_consistency(&self) -> Result<(), MdeError> {
        if self.metamodel.trim().is_empty() {
            return Err(MdeError::Metamodel("missing metamodel name".into()));
        }

        let mut enum_names = BTreeSet::new();
        for enum_def in &self.enums {
            if !enum_names.insert(enum_def.name.as_str()) {
                return Err(MdeError::Metamodel(format!(
                    "duplicate enum '{}'",
                    enum_def.name
                )));
            }
            if enum_def.values.is_empty() {
                return Err(MdeError::Metamodel(format!(
                    "enum '{}' has no values",
                    enum_def.name
                )));
            }
            let mut values = BTreeSet::new();
            for value in &enum_def.values {
                if !values.insert(value.name.as_str()) {
                    return Err(MdeError::Metamodel(format!(
                        "enum '{}' has duplicate value '{}'",
                        enum_def.name, value.name
                    )));
                }
            }
        }

        let mut concept_names = BTreeSet::new();
        for concept in &self.concepts {
            if !concept_names.insert(concept.name.as_str()) {
                return Err(MdeError::Metamodel(format!(
                    "duplicate concept '{}'",
                    concept.name
                )));
            }
            let mut attribute_names = BTreeSet::new();
            for attr in &concept.attributes {
                if !attribute_names.insert(attr.name.as_str()) {
                    return Err(MdeError::Metamodel(format!(
                        "concept '{}' has duplicate attribute '{}'",
                        concept.name, attr.name
                    )));
                }
                let known_type = SCALAR_TYPES.contains(&attr.ty.as_str())
                    || enum_names.contains(attr.ty.as_str());
                if !known_type {
                    return Err(MdeError::Metamodel(format!(
                        "concept '{}' attribute '{}' has unknown type '{}'",
                        concept.name, attr.name, attr.ty
                    )));
                }
                if let Some(item_enum) = &attr.item_enum
                    && !enum_names.contains(item_enum.as_str())
                {
                    return Err(MdeError::Metamodel(format!(
                        "concept '{}' attribute '{}' references unknown item enum '{}'",
                        concept.name, attr.name, item_enum
                    )));
                }
            }
            // Containment references are checked in a second pass below because
            // forward declarations are legal.
        }

        // Second pass for containment references (forward declarations are legal).
        for concept in &self.concepts {
            for child in &concept.contains {
                if !concept_names.contains(child.as_str()) {
                    return Err(MdeError::Metamodel(format!(
                        "concept '{}' contains unknown concept '{}'",
                        concept.name, child
                    )));
                }
            }
        }

        Ok(())
    }

    pub fn concept(&self, name: &str) -> Option<&ConceptDef> {
        self.concepts.iter().find(|c| c.name == name)
    }

    pub fn require_concept(&self, name: &str) -> Result<&ConceptDef, MdeError> {
        self.concept(name)
            .ok_or_else(|| MdeError::Generate(format!("metamodel has no concept '{name}'")))
    }

    pub fn enum_def(&self, name: &str) -> Option<&EnumDef> {
        self.enums.iter().find(|e| e.name == name)
    }

    pub fn require_enum(&self, name: &str) -> Result<&EnumDef, MdeError> {
        self.enum_def(name)
            .ok_or_else(|| MdeError::Generate(format!("metamodel has no enum '{name}'")))
    }

    pub fn enum_value(&self, enum_name: &str, value: &str) -> Option<&EnumValueDef> {
        self.enum_def(enum_name)?
            .values
            .iter()
            .find(|v| v.name == value)
    }

    /// Returns the names of all values of an enum, or `None` if it is unknown.
    pub fn enum_value_names(&self, enum_name: &str) -> Option<Vec<&str>> {
        Some(
            self.enum_def(enum_name)?
                .values
                .iter()
                .map(|v| v.name.as_str())
                .collect(),
        )
    }
}

impl EnumValueDef {
    pub fn label_or_name(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    pub fn description_or_empty(&self) -> &str {
        self.description.as_deref().unwrap_or("")
    }
}
