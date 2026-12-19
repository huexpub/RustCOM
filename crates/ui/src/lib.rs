//! Native desktop interface. The executable owns Windows packaging.
use gpui::{prelude::*, *};
use gpui_component::{
    Root, Theme, ThemeMode, TitleBar,
    input::{Input, InputEvent, InputState},
};
use rustcom_core::{
    self as uart, Config, DataBits, Direction, Event, FlowControl, Parity, PushResult, Session,
    Status, StopBits,
};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};

mod assets;
mod colors;
mod components;
mod desktop;
mod discovery;
mod history;
mod inspector;
mod log;
mod plugins;
mod profiles;
mod rule_editor;
mod search;
mod settings;
mod shell;
mod sidebar;
mod terminal;
#[cfg(test)]
mod tests;
use assets::AppAssets;
use components::*;
use log::{export, hex};
const BAUD: [u32; 12] = [
    1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1500000,
];
const END: [(&str, &str); 4] = [("无", ""), ("LF", "\n"), ("CR", "\r"), ("CRLF", "\r\n")];
const EXCLUDE_BLUETOOTH: &str = "蓝牙|Bluetooth|BTHENUM";
#[derive(Clone, PartialEq, Eq, Hash)]
enum Page {
    Terminal,
    History,
    Plugins,
    Plugin(String),
    Settings,
}
#[derive(Clone, Copy, PartialEq)]
enum SettingsTab {
    Filter,
    Display,
}
#[derive(Default)]
struct ExpandedRows(BTreeSet<(u64, usize)>);
impl ExpandedRows {
    fn discard_before(&mut self, seq: u64) {
        while self.0.first().is_some_and(|key| key.0 < seq) {
            self.0.pop_first();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SerialPanel {
    Expanded,
    AutoCollapsed,
    ManualCollapsed,
}

impl SerialPanel {
    fn toggle(&mut self) {
        *self = match self {
            Self::Expanded => Self::ManualCollapsed,
            _ => Self::Expanded,
        };
    }

    fn on_status(&mut self, previous: &Status, next: &Status, closing: bool) {
        match next {
            Status::Connected
                if !closing && *previous != Status::Connected && *self == Self::Expanded =>
            {
                *self = Self::AutoCollapsed
            }
            Status::Closed | Status::Failed(_) if *self == Self::AutoCollapsed => {
                *self = Self::Expanded
            }
            _ => {}
        }
    }
}

struct Desktop {
    page: Page,
    highlight_profiles: profiles::Profiles,
    find: search::Find,
    colors: colors::Colors,
    editor: rule_editor::RuleEditor,
    inspector: inspector::Inspector,
    plugins: plugins::PluginPage,
    panel: SerialPanel,
    settings_tab: SettingsTab,
    config: Config,
    profiles: HashMap<String, Config>,
    discovery: discovery::Discovery,
    hub: uart::SessionHub,
    terminal_port: Option<String>,
    terminal_connected_once: bool,
    retry: Option<desktop::Retry>,
    pending: usize,
    owner: Option<String>,
    status: Status,
    closing: bool,
    input: Entity<InputState>,
    filter_include: Entity<InputState>,
    filter_exclude: Entity<InputState>,
    port_filter: uart::PortFilter,
    events: VecDeque<Event>,
    blocks: uart::TextBlocks,
    block_scroll: ListState,
    idle_ms: u64,
    cursor: u64,
    skipped: u64,
    rx: u64,
    tx: u64,
    paused: bool,
    follow: bool,
    binary: bool,
    tx_hex: bool,
    ending: usize,
    dtr: bool,
    rts: bool,
    hex_scroll: ListState,
    message: String,
    history: VecDeque<Vec<u8>>,
    text_rows: ExpandedRows,
    hex_rows: ExpandedRows,
}
pub fn run() {
    gpui_platform::application()
        .with_assets(AppAssets)
        .run(|cx| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1160.), px(760.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(940.), px(620.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("RustCOM · UART".into()),
                        ..TitleBar::title_bar_options()
                    }),
                    ..TitleBar::window_options()
                },
                |w, cx| {
                    let view = cx.new(|cx| Desktop::new(w, cx));
                    #[cfg(test)]
                    view.update(cx, |s, cx| s.run_smoke(w, cx));
                    cx.new(|cx| Root::new(view, w, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
