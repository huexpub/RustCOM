//! Passive per-connection association between the serial page and enabled plugins.
//! New RX bytes come from the existing terminal read; no extra serial subscription or probe is created.
use super::*;
use rustcom_analysis::device::{TextMatcher, Watcher};
use rustcom_plugin_host::Plugin;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Association {
    pub(super) plugin: String,
    pub(super) title: String,
    pub(super) evidence: String,
}

struct Tracked {
    plugin: String,
    title: String,
    matcher: Option<TextMatcher>,
    hex: Vec<Vec<u8>>,
    usb: Vec<(u16, Option<u16>)>,
    evidence: Option<String>,
}

fn decode_hex_pattern(value: &str) -> Option<Vec<u8>> {
    let compact: String = value.split_whitespace().collect();
    if compact.is_empty() || compact.len() > 128 || compact.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(compact.len() / 2);
    for pair in compact.as_bytes().chunks_exact(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(bytes)
}

#[derive(Default)]
pub(super) struct DeviceTracker {
    loaded_epoch: Option<u64>,
    connection: Option<(String, u64)>,
    detectors: Vec<Tracked>,
    watcher: Watcher,
    byte_window: Vec<u8>,
    pub(super) associations: Vec<Association>,
    newly_detected: Vec<String>,
}

impl DeviceTracker {
    pub(super) fn sync_catalog(&mut self, entries: &[Plugin], busy: bool, epoch: u64) -> bool {
        if busy {
            if self.loaded_epoch.is_some()
                || !self.detectors.is_empty()
                || !self.associations.is_empty()
                || !self.newly_detected.is_empty()
            {
                self.loaded_epoch = None;
                self.detectors.clear();
                self.associations.clear();
                self.newly_detected.clear();
                self.watcher.reset();
                self.byte_window.clear();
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
        self.newly_detected.clear();
        self.watcher.reset();
        self.byte_window.clear();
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
            let hex = detection
                .rx_hex_patterns
                .iter()
                .filter_map(|pattern| decode_hex_pattern(pattern))
                .collect();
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
                hex,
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
        self.byte_window.clear();
        for detector in &mut self.detectors {
            if let Some(matcher) = &mut detector.matcher {
                matcher.reset();
            }
            detector.evidence = None;
        }
        self.associations.clear();
        self.newly_detected.clear();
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
            self.newly_detected.push(detector.plugin.clone());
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
                    && (detector
                        .matcher
                        .as_ref()
                        .is_some_and(|matcher| !matcher.matched())
                        || !detector.hex.is_empty())
            })
        {
            return false;
        }
        let mut changed = false;
        {
            let Self {
                watcher,
                detectors,
                byte_window,
                newly_detected,
                ..
            } = self;
            byte_window.extend_from_slice(bytes);
            let window = watcher.feed(bytes, ansi);
            for detector in detectors {
                if detector.evidence.is_some() {
                    continue;
                }
                if let Some(matcher) = &mut detector.matcher
                    && matcher.feed(window)
                {
                    detector.evidence = Some("RX 日志特征".into());
                    newly_detected.push(detector.plugin.clone());
                    changed = true;
                    continue;
                }
                if detector.hex.iter().any(|pattern| {
                    !pattern.is_empty()
                        && byte_window.len() >= pattern.len()
                        && byte_window
                            .windows(pattern.len())
                            .any(|window| window == pattern.as_slice())
                }) {
                    detector.evidence = Some("RX 字节特征".into());
                    newly_detected.push(detector.plugin.clone());
                    changed = true;
                }
            }
            const MAX_BYTE_WINDOW: usize = 4096;
            if byte_window.len() > MAX_BYTE_WINDOW {
                let drop = byte_window.len() - MAX_BYTE_WINDOW;
                byte_window.drain(..drop);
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
        self.byte_window.clear();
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

    /// Return which plugins became associated since the previous call, in match order.
    pub(super) fn take_newly_detected(&mut self) -> Vec<String> {
        std::mem::take(&mut self.newly_detected)
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceTracker;
    use rustcom_plugin_host::{Plugin, SerialDetection, SerialExtensions, SerialUsbMatch};

    fn plugin(id: &str, enabled: bool, detection: SerialDetection) -> Plugin {
        Plugin {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            short_name: None,
            icon: None,
            icon_svg: None,
            version: "1.0.0".into(),
            source: "test".into(),
            enabled,
            commands: vec![],
            capabilities: vec![],
            services: vec![],
            inspector: vec![],
            settings: vec![],
            settings_title: None,
            mcp: vec![],
            tab: Some(id.into()),
            groups: vec![],
            ui_presentation: rustcom_plugin_host::UiPresentation::Schema,
            serial_extensions: Some(SerialExtensions {
                version: 4,
                observe: false,
                detection: Some(detection),
                describe: Some("describe".into()),
                preview: None,
                execute: Some("execute".into()),
                decode: None,
            }),
            contributes: None,
            ui: None,
        }
    }
    fn rule(title: &str, pattern: &str) -> SerialDetection {
        SerialDetection {
            title: title.into(),
            rx_patterns: vec![pattern.into()],
            rx_hex_patterns: vec![],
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
        assert_eq!(
            tracker.take_newly_detected(),
            vec!["a".to_string(), "b".to_string()]
        );
        // New traffic cannot match the same detector twice; associations are stable.
        assert!(!tracker.observe_rx(b"boot:a boot:b", true));
        assert!(tracker.take_newly_detected().is_empty());
        assert_eq!(tracker.associations.len(), 2);
        // A reconnect revokes both the matches and the dismissed state.
        assert!(tracker.sync_connection(Some(("COM9", 8))));
        assert!(tracker.associations.is_empty());
        assert!(tracker.take_newly_detected().is_empty());
        assert!(tracker.observe_rx(b"boot:a", true));
        assert_eq!(tracker.associations.len(), 1);
        assert_eq!(tracker.associations[0].plugin, "a");
        assert_eq!(tracker.take_newly_detected(), vec!["a".to_string()]);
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

    #[test]
    fn hex_rx_patterns_match_across_chunks_and_require_reset_after_gap() {
        let detection = SerialDetection {
            title: "xMbus".into(),
            rx_patterns: vec![],
            rx_hex_patterns: vec!["FE A5".into()],
            usb: vec![],
        };
        let plugins = vec![plugin("xmbus", true, detection)];
        let mut tracker = DeviceTracker::default();
        tracker.sync_catalog(&plugins, false, 1);
        tracker.sync_connection(Some(("COM4", 1)));
        assert!(!tracker.observe_rx(&[0x00, 0xFE], true));
        assert!(tracker.observe_rx(&[0xA5, 0x03], true));
        assert_eq!(tracker.associations.len(), 1);
        assert_eq!(tracker.associations[0].evidence, "RX 字节特征");
        // Disconnect clears the rolling byte window.
        assert!(tracker.sync_connection(Some(("COM4", 2))));
        assert!(tracker.associations.is_empty());
        assert!(!tracker.observe_rx(&[0xFE], true));
        tracker.window_gap();
        assert!(!tracker.observe_rx(&[0xA5], true));
        assert!(tracker.associations.is_empty());
    }

    #[test]
    fn hex_rx_pattern_matches_start_of_oversized_chunk() {
        let detection = SerialDetection {
            title: "xMbus".into(),
            rx_patterns: vec![],
            rx_hex_patterns: vec!["FE A5".into()],
            usb: vec![],
        };
        let plugins = vec![plugin("xmbus", true, detection)];
        let mut tracker = DeviceTracker::default();
        tracker.sync_catalog(&plugins, false, 1);
        tracker.sync_connection(Some(("COM4", 1)));
        let mut chunk = vec![0u8; 6 * 1024];
        chunk[0] = 0xFE;
        chunk[1] = 0xA5;
        assert!(tracker.observe_rx(&chunk, true));
        assert_eq!(tracker.associations.len(), 1);
    }

    #[test]
    fn detection_notifications_are_drained_once_and_cleared_on_disconnect() {
        let detection = SerialDetection {
            title: "xMbus".into(),
            rx_patterns: vec![],
            rx_hex_patterns: vec!["FE A5".into()],
            usb: vec![],
        };
        let plugins = vec![plugin("xmbus", true, detection)];
        let mut tracker = DeviceTracker::default();
        tracker.sync_catalog(&plugins, false, 1);
        tracker.sync_connection(Some(("COM4", 1)));
        assert!(!tracker.observe_rx(&[0xFE], true));
        assert!(tracker.take_newly_detected().is_empty());
        assert!(tracker.observe_rx(&[0xA5], true));
        assert_eq!(tracker.associations.len(), 1);
        assert_eq!(tracker.take_newly_detected(), vec!["xmbus".to_string()]);
        assert!(!tracker.observe_rx(&[0xFE, 0xA5], true));
        assert!(tracker.take_newly_detected().is_empty());
        assert!(tracker.sync_connection(None));
        assert!(tracker.associations.is_empty());
        assert!(tracker.take_newly_detected().is_empty());
    }
}
