//! Native desktop interface. The executable owns Windows packaging.
use gpui::{prelude::*, *};
use gpui_component::{
    Root, TitleBar,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    tooltip::Tooltip,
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

mod appearance;
mod assets;
mod capture;
mod colors;
mod components;
mod desktop;
mod device;
mod discovery;
mod history;
mod inspector;
mod log;
mod log_time;
mod logfs;
mod minimap;
mod plugins;
mod preferences;
mod profiles;
mod recording;
mod remote;
mod replace;
mod rule_editor;
mod search;
mod settings;
mod shell;
mod sidebar;
mod terminal;
#[cfg(test)]
mod tests;
mod updates;
use appearance::rgb;
use assets::AppAssets;
use components::*;
use log::hex;
const BAUD: [u32; 12] = [
    1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1500000,
];
const END: [(&str, &str); 4] = [("无", ""), ("LF", "\n"), ("CR", "\r"), ("CRLF", "\r\n")];
const TX_DEFAULT_HEIGHT: f32 = 148.;
const TX_MIN_HEIGHT: f32 = 118.;
const TX_MAX_HEIGHT: f32 = 1200.;
const TX_MAX_VIEWPORT_FRACTION: f32 = 0.62;
const RX_FONT_DEFAULT: f32 = 13.;
const RX_FONT_MIN: f32 = 10.;
const RX_FONT_MAX: f32 = 24.;
const DEFAULT_MONO_FONT: &str = "Consolas";
const MONO_FONT_CANDIDATES: &[&str] = &[
    "Consolas",
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "Fira Code",
    "Source Code Pro",
    "Sarasa Mono SC",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Ubuntu Mono",
    "Hack",
    "Iosevka",
    "Inconsolata",
    "Courier New",
    "Lucida Console",
];
const EXCLUDE_BLUETOOTH: &str = "蓝牙|Bluetooth|BTHENUM";
actions!(rustcom, [ToggleNav, ToggleRightRail, ZoomIn, ZoomOut, ZoomReset]);
#[derive(Clone, PartialEq, Eq, Hash)]
enum Page {
    Terminal,
    History,
    Plugins,
    Plugin(String),
    Settings,
}
#[derive(Clone, PartialEq, Eq)]
enum SettingsTab {
    Filter,
    Baud,
    Display,
    History,
    Plugin(String),
    Remote,
    Appearance,
    Updates,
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
    nav_hidden: bool,
    always_on_top: bool,
    plugins: plugins::PluginPage,
    device: device::DeviceTracker,
    panel: SerialPanel,
    settings_tab: SettingsTab,
    updates: updates::Center,
    preferences: preferences::Store,
    record_default: bool,
    appearance: appearance::Mode,
    config: Config,
    profiles: HashMap<String, Config>,
    discovery: discovery::Discovery,
    hub: uart::SessionHub,
    terminal_port: Option<String>,
    terminal_connected_once: bool,
    retry: Option<desktop::Retry>,
    pending: usize,
    owner: Option<String>,
    stats: uart::SessionStats,
    status: Status,
    closing: bool,
    input: Entity<TextareaState>,
    filter_include: Entity<InputState>,
    filter_exclude: Entity<InputState>,
    port_filter: uart::PortFilter,
    events: VecDeque<Event>,
    blocks: uart::TextBlocks,
    minimap: minimap::Minimap,
    block_scroll: ListState,
    idle_ms: u64,
    time_mode: log_time::TimeMode,
    keep_log_on_connect: bool,
    seq_offset: u64,
    cursor: u64,
    skipped: u64,
    rx: u64,
    tx: u64,
    paused: bool,
    follow: bool,
    binary: bool,
    tx_hex: bool,
    ending: usize,
    tx_height: Pixels,
    tx_resize_origin: Option<(Pixels, Pixels)>,
    rx_font_size: f32,
    mono_font: String,
    available_mono_fonts: Vec<String>,
    zoom_bubble: Option<(u64, f32)>,
    zoom_bubble_seq: u64,
    plugin_nav_order: Vec<String>,
    icon_only_menu: bool,
    custom_bauds: Vec<u32>,
    custom_baud_input: Entity<InputState>,
    custom_baud_modal: bool,
    custom_baud_error: Option<String>,
    plugin_settings: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    settings_search: Entity<InputState>,
    remote_config: remote::RemoteConfig,
    remote_service: remote::RemoteService,
    remote_port_input: Entity<InputState>,
    remote_port_error: Option<String>,
    remote_web_password_input: Entity<InputState>,
    remote_last_sync: std::time::Instant,
    dtr: bool,
    rts: bool,
    hex_scroll: ListState,
    message: String,
    recording: recording::Recording,
    logfs: logfs::LogFs,
    archive: history::Archive,
    export_menu: bool,
    text_rows: ExpandedRows,
    hex_rows: ExpandedRows,
}
pub fn run() {
    if replace::run_if_helper() {
        return;
    }
    gpui_platform::application()
        .with_assets(AppAssets)
        .run(|cx| {
            gpui_component::init(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-b", ToggleNav, None),
                KeyBinding::new("ctrl-shift-b", ToggleRightRail, None),
                KeyBinding::new("ctrl-=", ZoomIn, None),
                KeyBinding::new("ctrl-+", ZoomIn, None),
                KeyBinding::new("ctrl-shift-=", ZoomIn, None),
                KeyBinding::new("ctrl--", ZoomOut, None),
                KeyBinding::new("ctrl-0", ZoomReset, None),
            ]);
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
                    let view = cx.new(|cx| {
                        let desktop = Desktop::new(w, cx);
                        desktop.appearance.apply(w, cx);
                        desktop
                    });
                    let weak_nav = view.downgrade();
                    cx.on_action(move |_: &ToggleNav, cx| {
                        let _ = weak_nav.update(cx, |s, cx| {
                            s.toggle_nav();
                            cx.notify();
                        });
                    });
                    let weak_right = view.downgrade();
                    cx.on_action(move |_: &ToggleRightRail, cx| {
                        let _ = weak_right.update(cx, |s, cx| {
                            s.toggle_right_rail();
                            cx.notify();
                        });
                    });
                    let weak_zoom_in = view.downgrade();
                    cx.on_action(move |_: &ZoomIn, cx| {
                        let _ = weak_zoom_in.update(cx, |s, cx| {
                            s.zoom_rx_font(s.rx_font_size + 1., cx);
                            cx.notify();
                        });
                    });
                    let weak_zoom_out = view.downgrade();
                    cx.on_action(move |_: &ZoomOut, cx| {
                        let _ = weak_zoom_out.update(cx, |s, cx| {
                            s.zoom_rx_font(s.rx_font_size - 1., cx);
                            cx.notify();
                        });
                    });
                    let weak_zoom_reset = view.downgrade();
                    cx.on_action(move |_: &ZoomReset, cx| {
                        let _ = weak_zoom_reset.update(cx, |s, cx| {
                            s.zoom_rx_font(RX_FONT_DEFAULT, cx);
                            cx.notify();
                        });
                    });
                    #[cfg(test)]
                    view.update(cx, |s, cx| s.run_smoke(w, cx));
                    cx.new(|cx| Root::new(view, w, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
