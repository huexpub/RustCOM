use super::{identifier, label};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

/// Opt in to structured query output without changing v4's Invoke or Result shape.
pub const SERIAL_QUERY_INPUT: &str = r#"{"serial_extensions":1}"#;
/// Version of serial-extension descriptors. Version 1 remains accepted;
/// version 2 adds passive `detection` and `floating` quick actions.
pub const SERIAL_EXTENSION_VERSION: u32 = 1;
pub const SERIAL_DESCRIPTOR_VERSION: u32 = 2;
const MAX_DETECTION_RULES: usize = 8;
const MAX_PATTERN_LEN: usize = 256;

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
    /// Safe built-in icon name rendered by the host. Arbitrary SVG is not loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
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
pub struct SerialUsbMatch {
    /// Four hexadecimal digits, for example `"303a"`.
    pub vid: String,
    /// Optional four-digit product ID; omitted matches any product of the vendor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<String>,
}

/// Passive association rule declared by a plugin. Any RX regex, raw RX byte
/// pattern or USB ID matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialDetection {
    pub title: String,
    #[serde(default)]
    pub rx_patterns: Vec<String>,
    /// Hex byte sequences (optional whitespace, 1..=64 bytes each), matched
    /// directly against a bounded rolling RX byte window. Intended for binary
    /// protocols whose frames cannot be reliably matched as text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rx_hex_patterns: Vec<String>,
    #[serde(default)]
    pub usb: Vec<SerialUsbMatch>,
}
fn hex_id(value: &str) -> bool {
    value.len() == 4 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
/// Decode a hex byte pattern such as `"FE A5"` or `"fea5"`.
/// Returns `None` for empty, odd-length, oversized or non-hex input.
pub fn decode_hex_pattern(value: &str) -> Option<Vec<u8>> {
    let compact: String = value.split_whitespace().collect();
    if compact.is_empty() || compact.len() > 128 || compact.len() % 2 != 0 {
        return None;
    }
    if !compact.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(compact.len() / 2);
    for pair in compact.as_bytes().chunks_exact(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(bytes)
}
impl SerialDetection {
    pub fn valid(&self) -> bool {
        let rules = self.rx_patterns.len() + self.rx_hex_patterns.len() + self.usb.len();
        rules > 0
            && self.rx_patterns.len() <= MAX_DETECTION_RULES
            && self.rx_hex_patterns.len() <= MAX_DETECTION_RULES
            && self.usb.len() <= MAX_DETECTION_RULES
            && label(&self.title)
            && self.rx_patterns.iter().all(|pattern| {
                !pattern.is_empty()
                    && pattern.len() <= MAX_PATTERN_LEN
                    && !pattern.chars().any(char::is_control)
            })
            && self
                .usb
                .iter()
                .all(|rule| hex_id(&rule.vid) && rule.pid.as_deref().is_none_or(hex_id))
            && self.rx_patterns.iter().collect::<HashSet<_>>().len() == self.rx_patterns.len()
            && self
                .rx_hex_patterns
                .iter()
                .all(|pattern| decode_hex_pattern(pattern).is_some())
            && self
                .rx_hex_patterns
                .iter()
                .map(|pattern| {
                    pattern
                        .split_whitespace()
                        .collect::<String>()
                        .to_ascii_uppercase()
                })
                .collect::<HashSet<_>>()
                .len()
                == self.rx_hex_patterns.len()
            && self
                .usb
                .iter()
                .map(|rule| {
                    (
                        rule.vid.to_ascii_lowercase(),
                        rule.pid.as_ref().map(|pid| pid.to_ascii_lowercase()),
                    )
                })
                .collect::<HashSet<_>>()
                .len()
                == self.usb.len()
            && (self.rx_patterns.is_empty()
                || regex::RegexSetBuilder::new(&self.rx_patterns)
                    .case_insensitive(true)
                    .multi_line(true)
                    .size_limit(128 * 1024)
                    .dfa_size_limit(512 * 1024)
                    .build()
                    .is_ok())
    }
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floating: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detection: Option<SerialDetection>,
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

fn icon_name(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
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
        let allowed_version = match self.version {
            1 => self.floating.is_empty() && self.detection.is_none(),
            SERIAL_DESCRIPTOR_VERSION => true,
            _ => false,
        };
        let populated = !self.panels.is_empty() || !self.toolbar.is_empty();
        let has_content = populated || !self.floating.is_empty() || self.detection.is_some();
        allowed_version
            && has_content
            && (self.version == SERIAL_DESCRIPTOR_VERSION || populated)
            && self.panels.len() <= 8
            && self.actions.len() <= 16
            && self.floating.len() <= 16
            && self.detection.as_ref().is_none_or(SerialDetection::valid)
            && self.actions.iter().all(|a| {
                identifier(&a.id)
                    && ids.insert(&a.id)
                    && identifier(&a.command)
                    && commands.insert(&a.command)
                    && a.icon.as_deref().is_none_or(icon_name)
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
            && unique(&self.floating)
            && self
                .floating
                .iter()
                .all(|key| check(key, SerialEffect::Control))
            && self.actions.iter().all(|a| {
                self.toolbar.contains(&a.id)
                    || self.floating.contains(&a.id)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v2(floating: &[&str], detection: Option<SerialDetection>) -> SerialExtensions {
        let mut actions: Vec<SerialAction> = Vec::new();
        for id in floating {
            let (command, effect) = match *id {
                "reset" | "reset2" => ("reset", SerialEffect::Control),
                "status" => ("status", SerialEffect::Query),
                _ => continue,
            };
            if !actions.iter().any(|action| action.id == command) {
                actions.push(SerialAction {
                    id: command.into(),
                    command: command.into(),
                    effect,
                    icon: None,
                });
            }
        }
        SerialExtensions {
            version: 2,
            panels: vec![],
            actions,
            toolbar: vec![],
            floating: floating.iter().map(|s| (*s).into()).collect(),
            detection,
        }
    }
    fn rule() -> SerialDetection {
        SerialDetection {
            title: "测试设备".into(),
            rx_patterns: vec![r"^\s*ready:1".into()],
            rx_hex_patterns: vec![],
            usb: vec![SerialUsbMatch {
                vid: "303A".into(),
                pid: Some("1001".into()),
            }],
        }
    }

    #[test]
    fn descriptor_v1_stays_valid_and_v2_adds_detection_and_floating() {
        let unknown = serde_json::from_str::<SerialExtensions>(
            r#"{"version":1,"panels":[],"toolbar":[],"unexpected":true}"#,
        );
        assert!(unknown.is_err());
        let ext: SerialExtensions = serde_json::from_value(json!({
            "version":1,
            "panels":[{"id":"p","title":"信息","view":"key_value","fields":["x"],"actions":["status"]}],
            "actions":[{"id":"status","command":"status","effect":"query"}],
            "toolbar":[]
        }))
        .unwrap();
        assert!(ext.valid());
        let mut v1 = v2(&[], Some(rule()));
        v1.version = 1;
        assert!(!v1.valid(), "v1 cannot use v2 fields");
        let detection_only = SerialExtensions {
            version: 2,
            panels: vec![],
            actions: vec![],
            toolbar: vec![],
            floating: vec![],
            detection: Some(rule()),
        };
        assert!(detection_only.valid());
    }

    #[test]
    fn floating_actions_must_be_unique_control_and_referenced() {
        assert!(v2(&["reset"], Some(rule())).valid());
        assert!(!v2(&["reset", "reset"], None).valid());
        assert!(
            !v2(&["status"], None).valid(),
            "query actions belong to panels"
        );
        assert!(!v2(&["missing"], None).valid());
        let mut v = v2(&[], Some(rule()));
        v.actions.push(SerialAction {
            id: "spare".into(),
            command: "spare".into(),
            effect: SerialEffect::Control,
            icon: None,
        });
        assert!(!v.valid(), "unreferenced actions stay invalid");
    }

    #[test]
    fn detection_rules_are_bounded_and_compile_like_the_matcher() {
        assert!(rule().valid());
        for bad in [
            SerialDetection {
                title: "".into(),
                ..rule()
            },
            SerialDetection {
                rx_patterns: vec![],
                usb: vec![],
                ..rule()
            },
            SerialDetection {
                rx_patterns: vec!["".into()],
                ..rule()
            },
            SerialDetection {
                rx_patterns: vec!["[bad".into()],
                ..rule()
            },
            SerialDetection {
                rx_patterns: vec!["\u{0007}".into()],
                ..rule()
            },
        ] {
            assert!(!bad.valid());
        }
        let mut wrong_vid = rule();
        wrong_vid.usb[0].vid = "303".into();
        assert!(!wrong_vid.valid());
        let mut no_pid = rule();
        no_pid.usb[0].pid = None;
        assert!(no_pid.valid());
        let mut duplicate = rule();
        duplicate
            .rx_patterns
            .extend(["ready:1".into(), "ready:1".into()]);
        assert!(!duplicate.valid());
        // Malformed or oversized declarations are rejected and never become active descriptors.
        let raw = json!({"version":2,"detection":{"title":"x","rx_patterns":["["]}});
        let invalid: SerialExtensions = serde_json::from_value(raw).unwrap();
        assert!(!invalid.valid());
    }

    #[test]
    fn hex_rx_patterns_support_binary_detection() {
        let detection = SerialDetection {
            title: "xMbus".into(),
            rx_patterns: vec![],
            rx_hex_patterns: vec!["FE A5".into()],
            usb: vec![],
        };
        assert!(detection.valid());
        assert_eq!(decode_hex_pattern("FE A5"), Some(vec![0xFE, 0xA5]));
        assert_eq!(decode_hex_pattern("fea5"), Some(vec![0xFE, 0xA5]));
        assert_eq!(decode_hex_pattern("FEA"), None);
        assert_eq!(decode_hex_pattern("GG"), None);
        assert_eq!(decode_hex_pattern(" "), None);
        for bad in ["", "FEA", "GG", "00 FF 0"] {
            let invalid = SerialDetection {
                rx_hex_patterns: vec![bad.into()],
                ..detection.clone()
            };
            assert!(!invalid.valid(), "{bad}");
        }
        let dup = SerialDetection {
            rx_hex_patterns: vec!["FE A5".into(), "fea5".into()],
            ..detection
        };
        assert!(!dup.valid());
        let parsed: SerialExtensions = serde_json::from_value(json!({
            "version": 2,
            "detection": {
                "title": "xMbus",
                "rx_hex_patterns": ["FE A5"]
            }
        }))
        .unwrap();
        assert!(parsed.valid());
    }
}
