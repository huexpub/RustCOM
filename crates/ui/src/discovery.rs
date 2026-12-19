//! Discovery owns only the last successful inventory, never sessions or selections.
use super::*;
use std::time::Instant;

const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Discovery {
    pub(super) ports: Vec<uart::PortInfo>,
    pub(super) error: Option<String>,
    has_snapshot: bool,
    next: Option<Instant>,
    running: bool,
    pub(super) refreshing: bool,
}

impl Discovery {
    fn begin(&mut self, now: Instant, manual: bool) -> bool {
        if self.running {
            // A manual request can use the pending background result.
            self.refreshing |= manual;
            return false;
        }
        if !manual && self.next.is_some_and(|due| now < due) {
            return false;
        }
        self.running = true;
        self.refreshing = manual;
        true
    }

    fn finish(&mut self, now: Instant, result: Result<Vec<uart::PortInfo>, String>) -> bool {
        self.next = Some(now + INTERVAL);
        self.running = false;
        let redraw = std::mem::take(&mut self.refreshing);
        match result {
            Ok(ports) => {
                let changed = !self.has_snapshot || self.ports != ports;
                if changed {
                    self.ports = ports;
                    self.has_snapshot = true;
                }
                self.error.take().is_some() || changed || redraw
            }
            Err(error) => {
                let changed = self.error.as_ref() != Some(&error);
                self.error = Some(error);
                changed || redraw
            }
        }
    }

    pub(super) fn missing(&self, name: &str) -> bool {
        self.has_snapshot
            && name != uart::DEMO
            && !self.ports.iter().any(|p| uart::same_port(&p.name, name))
    }

    pub(super) fn label(&self, name: &str) -> String {
        if self.missing(name) {
            format!("{name} · 未检测到")
        } else {
            name.to_owned()
        }
    }
}

impl Desktop {
    pub(super) fn scan_ports(&mut self, manual: bool, cx: &mut Context<Self>) {
        if !self.discovery.begin(Instant::now(), manual) {
            return;
        }
        let task = cx.background_executor().spawn(async {
            #[cfg(not(test))]
            {
                uart::ports()
            }
            #[cfg(test)]
            {
                Ok(Vec::new())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                if s.discovery.finish(Instant::now(), result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
impl Discovery {
    pub(super) fn simulate(&mut self, names: &[&str]) {
        let ports = names
            .iter()
            .map(|name| uart::PortInfo {
                name: name.to_string(),
                description: "Test serial".into(),
                manufacturer: String::new(),
                instance_id: name.to_string(),
                kind: uart::PortKind::Unknown,
            })
            .collect();
        self.finish(Instant::now(), Ok(ports));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn discovery_coalesces_manual_and_background_scans() {
        let mut state = Discovery::default();
        let now = Instant::now();
        assert!(state.begin(now, false));
        let later = now + INTERVAL * 3;
        assert!(!state.begin(later, false));
        assert!(!state.begin(later, true));
        assert!(state.refreshing);
        assert!(state.finish(later, Ok(vec![])));
        assert!(!state.begin(later, false));
        assert!(state.begin(later + INTERVAL, false));
        assert!(!state.refreshing);
        assert!(!state.finish(later + INTERVAL, Ok(vec![])));
        assert!(state.begin(later + INTERVAL, true));
    }

    #[core::prelude::v1::test]
    fn discovery_hotplug_keeps_last_snapshot_on_failure() {
        let mut state = Discovery::default();
        let now = Instant::now();
        assert!(!state.missing("COM7"));
        state.simulate(&["COM7"]);
        assert!(!state.missing(r"\\.\com7"));
        let mut ports = state.ports.clone();
        assert!(!state.finish(now, Ok(ports.clone())));
        ports[0].description = "Updated".into();
        assert!(state.finish(now, Ok(ports.clone())));
        assert!(state.finish(now, Err("busy".into())));
        assert!(!state.finish(now, Err("busy".into())));
        assert_eq!(state.ports, ports);
        assert!(state.finish(now, Ok(ports)));
        assert!(state.error.is_none());
        assert!(state.finish(now, Ok(vec![])));
        assert_eq!(state.label("COM7"), "COM7 · 未检测到");
        assert!(!state.missing(uart::DEMO));
        state.simulate(&["COM7"]);
        assert_eq!(state.label("COM7"), "COM7");
    }
}
