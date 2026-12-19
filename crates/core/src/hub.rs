//! App-wide serial sessions shared by the terminal and plugins per port.
//! Each entry owns one Session/Access; consumers attach and release independently.
use super::*;
use std::collections::{BTreeSet, HashMap, HashSet};

/// A holder of a shared port session. Plugin IDs let the UI and host release
/// exactly the lease that a plugin selected, without affecting other consumers.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PortConsumer {
    Terminal,
    Plugin(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortSnapshot {
    pub config: Config,
    pub status: Status,
    pub terminal: bool,
    pub plugins: Vec<String>,
    pub stats: SessionStats,
}

struct Entry {
    config: Config,
    session: Session,
    consumers: HashSet<PortConsumer>,
}

#[derive(Default)]
pub struct SessionHub {
    entries: HashMap<String, Entry>,
}

fn normalize(port: &str) -> String {
    let name = port.trim();
    let name = name
        .strip_prefix(r"\\.\")
        .or_else(|| name.strip_prefix("//./"))
        .unwrap_or(name);
    name.to_ascii_uppercase()
}

/// Compare discovery and selection names using the session hub's identity rules.
pub fn same_port(left: &str, right: &str) -> bool {
    normalize(left) == normalize(right)
}

fn same_config(left: &Config, right: &Config) -> bool {
    same_port(&left.port, &right.port)
        && left.baud == right.baud
        && left.bits == right.bits
        && left.parity == right.parity
        && left.stop == right.stop
        && left.flow == right.flow
}

fn describe(config: &Config) -> String {
    format!(
        "{} baud · {}{}{} · {}",
        config.baud,
        u8::from(config.bits),
        match config.parity {
            Parity::None => "N",
            Parity::Even => "E",
            Parity::Odd => "O",
        },
        match config.stop {
            StopBits::One => 1,
            StopBits::Two => 2,
        },
        match config.flow {
            FlowControl::None => "无流控",
            FlowControl::Hardware => "RTS/CTS",
            FlowControl::Software => "XON/XOFF",
        }
    )
}

impl SessionHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the shared Access for a port. The first consumer opens the session;
    /// later consumers with identical parameters reuse it. A conflicting config
    /// is rejected instead of opening the same COM port twice.
    pub fn acquire(&mut self, config: Config, consumer: PortConsumer) -> Result<Access, String> {
        let key = normalize(&config.port);
        if key.is_empty() {
            return Err("串口名称不能为空".into());
        }
        if let Some(entry) = self.entries.get_mut(&key) {
            if !same_config(&entry.config, &config) {
                return Err(format!(
                    "{} 已由其他会话以 {} 打开，请使用相同参数再连接",
                    entry.config.port,
                    describe(&entry.config)
                ));
            }
            entry.consumers.insert(consumer);
            return Ok(entry.session.access());
        }
        let session = Session::open(config.clone()).map_err(|error| error.to_string())?;
        let access = session.access();
        self.entries.insert(
            key,
            Entry {
                config,
                session,
                consumers: HashSet::from([consumer]),
            },
        );
        Ok(access)
    }

    /// Attach a consumer to an already-open port without opening a new session.
    pub fn attach_existing(
        &mut self,
        port: &str,
        consumer: PortConsumer,
    ) -> Result<Access, String> {
        let key = normalize(port);
        let entry = self
            .entries
            .get_mut(&key)
            .ok_or_else(|| "所选串口尚未打开".to_string())?;
        entry.consumers.insert(consumer);
        Ok(entry.session.access())
    }

    /// Detach one consumer. If it was the last reference, the Session is dropped
    /// (closing/revoking it and freeing the port). Returns whether the port closed.
    pub fn release(&mut self, port: &str, consumer: &PortConsumer) -> bool {
        let key = normalize(port);
        let last = if let Some(entry) = self.entries.get_mut(&key) {
            entry.consumers.remove(consumer);
            entry.consumers.is_empty()
        } else {
            return false;
        };
        if last {
            drop(self.entries.remove(&key));
            true
        } else {
            false
        }
    }

    /// Reopen a failed or closed port session while preserving existing consumer refs.
    /// Failed sessions preserve their capture via `reopen`; closed sessions open fresh.
    /// Successful replacement yields a new Access generation; old Access clones are
    /// revoked by dropping the previous Session.
    pub fn reconnect(&mut self, port: &str) -> Result<Access, String> {
        let key = normalize(port);
        let entry = self
            .entries
            .get_mut(&key)
            .ok_or_else(|| "所选串口尚未打开".to_string())?;
        match entry.session.read(0).status {
            Status::Failed(_) => {
                let next = entry
                    .session
                    .reopen()
                    .map_err(|error| format!("重新连接失败 · {error}"))?;
                entry.session = next;
                Ok(entry.session.access())
            }
            Status::Opening | Status::Connected => Ok(entry.session.access()),
            Status::Closed => {
                let next = Session::open(entry.config.clone())
                    .map_err(|error| format!("重新打开失败 · {error}"))?;
                entry.session = next;
                Ok(entry.session.access())
            }
        }
    }

    pub fn session(&self, port: &str) -> Option<&Session> {
        self.entries
            .get(&normalize(port))
            .map(|entry| &entry.session)
    }

    pub fn config(&self, port: &str) -> Option<&Config> {
        self.entries
            .get(&normalize(port))
            .map(|entry| &entry.config)
    }

    pub fn snapshot(&self, port: &str) -> Option<PortSnapshot> {
        let entry = self.entries.get(&normalize(port))?;
        Some(self.snapshot_entry(entry))
    }

    fn snapshot_entry(&self, entry: &Entry) -> PortSnapshot {
        let status = entry.session.read(0).status;
        let plugins = entry
            .consumers
            .iter()
            .filter_map(|consumer| match consumer {
                PortConsumer::Plugin(id) => Some(id.clone()),
                PortConsumer::Terminal => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        PortSnapshot {
            config: entry.config.clone(),
            status,
            terminal: entry.consumers.contains(&PortConsumer::Terminal),
            plugins,
            stats: entry.session.stats(),
        }
    }

    /// All open ports sorted by normalized name, for deterministic UI listings.
    pub fn snapshots(&self) -> Vec<PortSnapshot> {
        let mut keys: Vec<_> = self.entries.keys().cloned().collect();
        keys.sort();
        keys.iter()
            .filter_map(|key| self.entries.get(key))
            .map(|entry| self.snapshot_entry(entry))
            .collect()
    }

    pub fn is_open(&self, port: &str) -> bool {
        self.entries.contains_key(&normalize(port))
    }

    pub fn consumers(&self, port: &str) -> usize {
        self.entries
            .get(&normalize(port))
            .map_or(0, |entry| entry.consumers.len())
    }

    /// Test support: create an additional loopback-backed port entry under a
    /// synthetic port name so multi-port behavior can be tested without hardware.
    /// Route the actual Session through the built-in loopback while keeping the
    /// requested Config as the shared port identity.
    #[doc(hidden)]
    #[cfg(any(test, debug_assertions))]
    pub fn acquire_loopback_as(
        &mut self,
        port_name: &str,
        config: Config,
        consumer: PortConsumer,
    ) -> Result<Access, String> {
        let mut identity = config.clone();
        identity.port = port_name.to_owned();
        let key = normalize(port_name);
        if let Some(entry) = self.entries.get_mut(&key) {
            if !same_config(&entry.config, &identity) {
                return Err(format!(
                    "{} 已由其他会话以 {} 打开，请使用相同参数再连接",
                    entry.config.port,
                    describe(&entry.config)
                ));
            }
            entry.consumers.insert(consumer);
            return Ok(entry.session.access());
        }
        let mut actual = config;
        actual.port = DEMO.to_owned();
        let session = Session::open(actual).map_err(|error| error.to_string())?;
        let access = session.access();
        self.entries.insert(
            key,
            Entry {
                config: identity,
                session,
                consumers: HashSet::from([consumer]),
            },
        );
        Ok(access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_connected(session: &Session) {
        let start = Instant::now();
        while session.read(0).status != Status::Connected {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn same_port_shares_one_session_and_closes_after_last_consumer() {
        let mut hub = SessionHub::new();
        let config = Config::default();
        let terminal = hub.acquire(config.clone(), PortConsumer::Terminal).unwrap();
        let plugin_a = hub
            .acquire(config.clone(), PortConsumer::Plugin("a".into()))
            .unwrap();
        let plugin_b = hub
            .acquire(config, PortConsumer::Plugin("b".into()))
            .unwrap();
        assert_eq!(terminal.generation(), plugin_a.generation());
        assert_eq!(plugin_a.generation(), plugin_b.generation());
        assert_eq!(hub.consumers(DEMO), 3);
        wait_connected(hub.session(DEMO).unwrap());
        let mut other = config_diff(Config::default());
        other.baud = 9600;
        let error = match hub.acquire(other, PortConsumer::Plugin("c".into())) {
            Err(error) => error,
            Ok(_) => panic!("conflicting configuration must be rejected"),
        };
        assert!(error.contains("相同参数"), "{error}");
        assert_eq!(hub.consumers(DEMO), 3);

        let terminal_access = terminal.clone();
        assert!(!hub.release(DEMO, &PortConsumer::Terminal));
        assert!(terminal_access.connected());
        assert!(!hub.release(DEMO, &PortConsumer::Plugin("a".into())));
        assert_eq!(hub.snapshot(DEMO).unwrap().plugins, vec!["b"]);
        assert!(hub.release(DEMO, &PortConsumer::Plugin("b".into())));
        assert!(hub.session(DEMO).is_none());
        assert!(!terminal_access.connected());
        let fresh = hub
            .acquire(Config::default(), PortConsumer::Terminal)
            .unwrap();
        assert_ne!(fresh.generation(), terminal.generation());
    }

    fn config_diff(mut config: Config) -> Config {
        config.baud = 9600;
        config
    }

    #[test]
    fn different_ports_have_independent_sessions_and_traffic() {
        let mut hub = SessionHub::new();
        let com2 = hub
            .acquire_loopback_as("COM2", Config::default(), PortConsumer::Terminal)
            .unwrap();
        let com3 = hub
            .acquire_loopback_as(
                "COM3",
                Config::default(),
                PortConsumer::Plugin("modbus".into()),
            )
            .unwrap();
        assert_ne!(com2.generation(), com3.generation());
        wait_connected(hub.session("COM2").unwrap());
        wait_connected(hub.session("COM3").unwrap());
        hub.session("COM2")
            .unwrap()
            .write(b"two\n".to_vec())
            .unwrap();
        hub.session("COM3")
            .unwrap()
            .write(b"three\n".to_vec())
            .unwrap();
        let start = Instant::now();
        while hub.session("COM2").unwrap().read(0).rx < 4
            || hub.session("COM3").unwrap().read(0).rx < 6
        {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        let two = hub.session("COM2").unwrap().read(0);
        let three = hub.session("COM3").unwrap().read(0);
        let two_rx: Vec<u8> = two
            .events
            .iter()
            .filter(|event| event.dir == Direction::Rx)
            .flat_map(|event| event.bytes.iter().copied())
            .collect();
        let three_rx: Vec<u8> = three
            .events
            .iter()
            .filter(|event| event.dir == Direction::Rx)
            .flat_map(|event| event.bytes.iter().copied())
            .collect();
        assert_eq!(two_rx, b"two\n");
        assert_eq!(three_rx, b"three\n");
        assert!(hub.release("COM2", &PortConsumer::Terminal));
        assert!(hub.session("COM2").is_none());
        assert!(hub.session("COM3").unwrap().access().connected());
        assert!(hub.release("COM3", &PortConsumer::Plugin("modbus".into())));
        assert!(hub.snapshots().is_empty());
    }
}
