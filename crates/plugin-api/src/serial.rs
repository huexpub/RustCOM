use super::{identifier, label};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

/// Opt in to structured query output without changing v4's Invoke or Result shape.
pub const SERIAL_QUERY_INPUT: &str = r#"{"serial_extensions":1}"#;
pub const SERIAL_EXTENSION_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialEffect {
    Query,
    Control,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialAction {
    pub id: String,
    pub command: String,
    pub effect: SerialEffect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialPanel {
    pub id: String,
    pub title: String,
    pub view: String,
    pub fields: Vec<String>,
    #[serde(default)]
    pub initial: Vec<[String; 2]>,
    #[serde(default)]
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialExtensions {
    pub version: u32,
    #[serde(default)]
    pub panels: Vec<SerialPanel>,
    #[serde(default)]
    pub actions: Vec<SerialAction>,
    #[serde(default)]
    pub toolbar: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialResult {
    pub version: u32,
    pub fields: Vec<[String; 2]>,
}

pub fn valid_fields(fields: &[[String; 2]]) -> bool {
    let mut seen = HashSet::new();
    fields.len() <= 16
        && fields.iter().all(|[key, value]| {
            identifier(key)
                && seen.insert(key)
                && value.len() <= 256
                && !value.chars().any(char::is_control)
        })
}

fn unique(ids: &[String]) -> bool {
    let mut seen = HashSet::new();
    ids.iter().all(|key| identifier(key) && seen.insert(key))
}

impl SerialExtensions {
    pub fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        let mut commands = HashSet::new();
        let check = |key: &String, effect| {
            self.actions
                .iter()
                .any(|a| &a.id == key && a.effect == effect)
        };
        self.version == SERIAL_EXTENSION_VERSION
            && self.panels.len() <= 8
            && self.actions.len() <= 16
            && !(self.panels.is_empty() && self.toolbar.is_empty())
            && self.actions.iter().all(|a| {
                identifier(&a.id)
                    && ids.insert(&a.id)
                    && identifier(&a.command)
                    && commands.insert(&a.command)
            })
            && self.panels.iter().all(|p| {
                identifier(&p.id)
                    && ids.insert(&p.id)
                    && label(&p.title)
                    && p.view == "key_value"
                    && (1..=16).contains(&p.fields.len())
                    && unique(&p.fields)
                    && valid_fields(&p.initial)
                    && p.initial.iter().all(|[key, _]| p.fields.contains(key))
                    && unique(&p.actions)
                    && p.actions.iter().all(|key| check(key, SerialEffect::Query))
            })
            && unique(&self.toolbar)
            && self
                .toolbar
                .iter()
                .all(|key| check(key, SerialEffect::Control))
            && self.actions.iter().all(|a| {
                self.toolbar.contains(&a.id)
                    || self.panels.iter().any(|p| p.actions.contains(&a.id))
            })
    }
}

// A newer or malformed optional extension cannot disable an otherwise compatible tab.
pub(super) fn optional<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<SerialExtensions>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Candidate {
        Known(SerialExtensions),
        Unsupported(serde::de::IgnoredAny),
    }
    Ok(match Candidate::deserialize(d)? {
        Candidate::Known(ext) if ext.valid() => Some(ext),
        _ => None,
    })
}
