//! Passive per-connection association between the serial page and enabled plugins.
//! New RX bytes come from the existing terminal read; no extra serial subscription or probe is created.
use super::*;
use rustcom_analysis::device::{TextMatcher, Watcher};
use rustcom_plugin_host::Plugin;

pub(super) const MAX_VISIBLE_MATCHES: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Association {
    pub(super) plugin: String,
    pub(super) title: String,
    pub(super) evidence: String,
}

struct Tracked {
    plugin: String,
    title: String,
    matcher: Option<TextMatcher>,
    usb: Vec<(u16, Option<u16>)>,
    evidence: Option<String>,
}

#[derive(Default)]
pub(super) struct DeviceTracker {
    loaded_epoch: Option<u64>,
    connection: Option<(String, u64)>,
    detectors: Vec<Tracked>,
    watcher: Watcher,
    pub(super) associations: Vec<Association>,
    pub(super) hidden: bool,
}

impl DeviceTracker {
    pub(super) fn sync_catalog(&mut self, entries: &[Plugin], busy: bool, epoch: u64) -> bool {
        if busy {
            if self.loaded_epoch.is_some()
                || !self.detectors.is_empty()
                || !self.associations.is_empty()
            {
                self.loaded_epoch = None;
                self.detectors.clear();
                self.associations.clear();
                self.watcher.reset();
                return true;
            }
            return false;
        }
        if self.loaded_epoch == Some(epoch) {
            return false;
        }
        self.loaded_epoch = Some(epoch);
        self.detectors.clear();
        self.associations.clear();
        self.watcher.reset();
        self.hidden = false;
        for plugin in entries.iter().filter(|plugin| plugin.enabled) {
            let Some(detection) = plugin
                .serial_extensions
                .as_ref()
                .and_then(|ext| ext.detection.as_ref())
            else {
                continue;
            };
            let matcher = if detection.rx_patterns.is_empty() {
                None
            } else {
                let Ok(matcher) = TextMatcher::compile(&detection.rx_patterns) else {
                    continue;
                };
                Some(matcher)
            };
            let usb = detection
                .usb
                .iter()
                .filter_map(|rule| {
                    let vid = u16::from_str_radix(&rule.vid, 16).ok()?;
                    let pid = match &rule.pid {
                        Some(pid) => Some(u16::from_str_radix(pid, 16).ok()?),
                        None => None,
                    };
                    Some((vid, pid))
                })
                .collect();
            self.detectors.push(Tracked {
                plugin: plugin.id.clone(),
                title: detection.title.clone(),
                matcher,
                usb,
                evidence: None,
            });
        }
        true
    }

    /// A generation change or disconnect clears every association, including a hidden panel.
    pub(super) fn sync_connection(&mut self, connection: Option<(&str, u64)>) -> bool {
        let same = match (&self.connection, connection) {
            (None, None) => true,
            (Some((port, generation)), Some((next_port, next_generation))) => {
                *generation == next_generation && uart::same_port(port, next_port)
            }
            _ => false,
        };
        if same {
            return false;
        }
        self.connection = connection.map(|(port, generation)| (port.to_owned(), generation));
        self.watcher.reset();
        for detector in &mut self.detectors {
            if let Some(matcher) = &mut detector.matcher {
                matcher.reset();
            }
            detector.evidence = None;
        }
        self.associations.clear();
        self.hidden = false;
        true
    }

    pub(super) fn observe_usb(&mut self, usb: Option<(u16, u16)>) -> bool {
        if self.connection.is_none() {
            return false;
        }
        let Some((vid, pid)) = usb else {
            return false;
        };
        let mut changed = false;
        for detector in &mut self.detectors {
            if detector.evidence.is_some()
                || !detector.usb.iter().any(|(want_vid, want_pid)| {
                    *want_vid == vid && want_pid.is_none_or(|value| value == pid)
                })
            {
                continue;
            }
            detector.evidence = Some(format!("USB {vid:04X}:{pid:04X}"));
            changed = true;
        }
        if changed {
            self.rebuild_associations();
        }
        changed
    }

    pub(super) fn observe_rx(&mut self, bytes: &[u8], ansi: bool) -> bool {
        if self.connection.is_none()
            || !self.detectors.iter().any(|detector| {
                detector.evidence.is_none()
                    && detector
                        .matcher
                        .as_ref()
                        .is_some_and(|matcher| !matcher.matched())
            })
        {
            return false;
        }
        let mut changed = false;
        {
            let Self {
                watcher, detectors, ..
            } = self;
            let window = watcher.feed(bytes, ansi);
            for detector in detectors {
                if detector.evidence.is_some() {
                    continue;
                }
                if let Some(matcher) = &mut detector.matcher
                    && matcher.feed(window)
                {
                    detector.evidence = Some("RX 日志特征".into());
                    changed = true;
                }
            }
        }
        if changed {
            self.rebuild_associations();
        }
        changed
    }

    /// A skipped range may contain an arbitrary time gap; never join text across it.
    pub(super) fn window_gap(&mut self) {
        self.watcher.reset();
    }

    fn rebuild_associations(&mut self) {
        self.associations = self
            .detectors
            .iter()
            .filter_map(|detector| {
                Some(Association {
                    plugin: detector.plugin.clone(),
                    title: detector.title.clone(),
                    evidence: detector.evidence.clone()?,
                })
            })
            .collect();
    }

    pub(super) fn toggle_hidden(&mut self) {
        if !self.associations.is_empty() {
            self.hidden = !self.hidden;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceTracker;
    use rustcom_plugin_host::{
        Plugin, SerialDetection, SerialEffect, SerialExtensions, SerialUsbMatch,
    };

    fn plugin(id: &str, enabled: bool, detection: SerialDetection) -> Plugin {
        Plugin {
            id: id.into(),
            name: id.into(),
            version: "1.0.0".into(),
            source: "test".into(),
            enabled,
            commands: vec![],
            capabilities: vec![],
            tab: id.into(),
            groups: vec![],
            serial_extensions: Some(SerialExtensions {
                version: 2,
                panels: vec![],
                actions: vec![rustcom_plugin_host::SerialAction {
                    id: "status".into(),
                    command: "status".into(),
                    effect: SerialEffect::Control,
                }],
                toolbar: vec![],
                floating: vec!["status".into()],
                detection: Some(detection),
            }),
        }
    }
    fn rule(title: &str, pattern: &str) -> SerialDetection {
        SerialDetection {
            title: title.into(),
            rx_patterns: vec![pattern.into()],
            usb: vec![],
        }
    }

    #[test]
    fn rx_matches_across_chunks_and_multiple_plugins_and_resets_on_generation() {
        let plugins = vec![
            plugin("a", true, rule("设备 A", "boot:a")),
            plugin("b", true, rule("设备 B", "boot:b")),
        ];
        let mut tracker = DeviceTracker::default();
        assert!(tracker.sync_catalog(&plugins, false, 1));
        assert!(tracker.sync_connection(Some(("COM9", 7))));
        assert!(!tracker.sync_connection(Some(("COM9", 7))));
        assert!(!tracker.observe_rx(b"boot:", true));
        assert!(tracker.observe_rx(b"a and boot:bs", true));
        assert_eq!(tracker.associations.len(), 2);
        assert_eq!(tracker.associations[0].plugin, "a");
        assert_eq!(tracker.associations[1].title, "设备 B");
        tracker.toggle_hidden();
        assert!(tracker.hidden);
        // New traffic cannot match the same detector twice; associations are stable.
        assert!(!tracker.observe_rx(b"boot:a boot:b", true));
        assert_eq!(tracker.associations.len(), 2);
        // A reconnect revokes both the matches and the dismissed state.
        assert!(tracker.sync_connection(Some(("COM9", 8))));
        assert!(tracker.associations.is_empty() && !tracker.hidden);
        assert!(tracker.observe_rx(b"boot:a", true));
        assert_eq!(tracker.associations.len(), 1);
        assert_eq!(tracker.associations[0].plugin, "a");
        assert!(!tracker.sync_connection(Some(("COM9", 8))));
        assert!(tracker.sync_connection(None));
        assert!(tracker.associations.is_empty());
        assert!(!tracker.observe_rx(b"boot:a", true));
    }

    #[test]
    fn usb_and_text_evidence_ignore_disabled_and_busy_catalogs() {
        let mut detector = rule("USB 设备", "^unused");
        detector.rx_patterns.clear();
        detector.usb = vec![
            SerialUsbMatch {
                vid: "030a".into(),
                pid: Some("1001".into()),
            },
            SerialUsbMatch {
                vid: "1234".into(),
                pid: None,
            },
        ];
        let plugins = vec![
            plugin("usb", true, detector.clone()),
            plugin("off", false, rule("隐藏", "secret")),
        ];
        let mut tracker = DeviceTracker::default();
        tracker.sync_catalog(&plugins, false, 2);
        tracker.sync_connection(Some(("COM2", 1)));
        assert!(tracker.associations.is_empty());
        assert!(!tracker.observe_usb(Some((0x1a86, 0x7523))));
        assert!(tracker.observe_usb(Some((0x1234, 0xabcd))));
        assert_eq!(tracker.associations.len(), 1);
        assert_eq!(tracker.associations[0].evidence, "USB 1234:ABCD");
        assert!(!tracker.observe_rx(b"secret", true));
        // Busy reload clears visible association immediately, then rebuilds descriptor set.
        assert!(tracker.sync_catalog(&plugins, true, 2));
        assert!(tracker.associations.is_empty());
        assert!(tracker.sync_catalog(&plugins, false, 2));
        assert!(!tracker.sync_catalog(&plugins, false, 2));
        assert!(tracker.observe_usb(Some((0x030a, 0x1001))));
        assert_eq!(tracker.associations[0].plugin, "usb");
    }

    #[test]
    fn utf8_fragment_and_ansi_do_not_create_false_matches() {
        let plugins = vec![
            plugin("esp", true, rule("设备", "ESP-ROM:esp32s3")),
            plugin("other", true, rule("其他", "ESP-ROM:esp32")),
        ];
        let mut tracker = DeviceTracker::default();
        tracker.sync_catalog(&plugins, false, 1);
        tracker.sync_connection(Some(("COM1", 1)));
        assert!(!tracker.observe_rx(b"\x1b[32mESP-", true));
        assert!(tracker.observe_rx(b"ROM:esp32", true));
        assert_eq!(tracker.associations.len(), 1);
        assert_eq!(tracker.associations[0].plugin, "other");
        tracker.window_gap();
        tracker.sync_connection(Some(("COM2", 2)));
        assert!(!tracker.observe_rx(b"\x1b[", true));
        assert!(tracker.associations.is_empty());
        assert!(tracker.observe_rx(b"32mESP-ROM:esp32s3", true));
        assert_eq!(tracker.associations.len(), 2);
    }
}
