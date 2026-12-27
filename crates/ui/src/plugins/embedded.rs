//! Windows native-window embedding primitives for plugin-owned UI.
//!
//! This module deliberately owns only the host-side window boundary. The plugin
//! still owns its GPUI application and rendering tree in its own process.

use super::*;
use rustcom_plugin_host::{
    Plugin, UiConnectionState, UiDataBits, UiFlowControl, UiHighlightRule, UiHostAction,
    UiHostState, UiParity, UiPortOption, UiPresentation, UiStopBits, UiThemeMode, UiTone,
};

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{
        GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, PostMessageW, SW_HIDE, SW_SHOW, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetParent,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, GetWindowLongPtrW, GetClientRect, WA_ACTIVE,
        WA_INACTIVE, WM_ACTIVATE, WS_CAPTION, WS_CHILD, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
        WS_SYSMENU, WS_THICKFRAME,
    },
};

#[cfg(windows)]
fn play_system_beep(tone: UiTone) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBeep(u_type: u32) -> i32;
    }
    let kind: u32 = match tone {
        UiTone::Danger => 0x0000_0010,  // MB_ICONHAND
        UiTone::Warning => 0x0000_0030, // MB_ICONEXCLAMATION
        _ => 0x0000_0040,               // MB_ICONASTERISK
    };
    unsafe {
        let _ = MessageBeep(kind);
    }
}

#[cfg(not(windows))]
fn play_system_beep(_tone: UiTone) {}

/// A native child window owned by a plugin process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EmbeddedWindow {
    parent: isize,
    child: isize,
}

impl EmbeddedWindow {
    /// Attach a plugin window to a RustCOM host window.
    #[cfg(windows)]
    pub(crate) fn attach(parent: isize, child: isize) -> Result<Self, String> {
        if parent == 0 || child == 0 {
            return Err("宿主窗口或插件窗口句柄为空".into());
        }
        let parent = parent as HWND;
        let child = child as HWND;
        unsafe {
            let style = GetWindowLongPtrW(child, GWL_STYLE);
            let child_style = (style as u32
                | WS_CHILD)
                & !(WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX);
            SetWindowLongPtrW(child, GWL_STYLE, child_style as isize);
            if SetParent(child, parent) == 0 {
                return Err("无法设置插件窗口父窗口".into());
            }
            SetWindowPos(
                child,
                0 as HWND,
                0,
                0,
                1,
                1,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
            ShowWindow(child, SW_HIDE);
        }
        Ok(Self {
            parent: parent as isize,
            child: child as isize,
        })
    }

    /// Resize the embedded window in host-client coordinates.
    #[cfg(windows)]
    pub(crate) fn resize(&self, x: i32, y: i32, width: i32, height: i32) {
        unsafe {
            SetWindowPos(
                self.child as HWND,
                0 as HWND,
                x,
                y,
                width.max(1),
                height.max(1),
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER,
            );
        }
    }

    /// Show or hide the plugin window without destroying its process.
    #[cfg(windows)]
    pub(crate) fn set_visible(&self, visible: bool) {
        let child = self.child as HWND;
        unsafe {
            ShowWindow(child, if visible { SW_SHOW } else { SW_HIDE });
            // WS_CHILD windows never receive top-level WM_ACTIVATE automatically;
            // notifying the child asynchronously lets embedded GPUI windows show blinking carets.
            let _ = PostMessageW(
                child,
                WM_ACTIVATE,
                if visible { WA_ACTIVE } else { WA_INACTIVE } as usize,
                0,
            );
        }
    }

    #[allow(dead_code)]
    pub(crate) fn parent(&self) -> isize {
        self.parent
    }

    #[allow(dead_code)]
    pub(crate) fn child(&self) -> isize {
        self.child
    }
}

/// Return the native HWND for the GPUI window currently being rendered.
#[cfg(windows)]
pub(crate) fn gpui_hwnd(window: &gpui::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?.as_raw();
    match handle {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Toggle the host window's Windows topmost z-order flag.
#[cfg(windows)]
pub(crate) fn set_always_on_top(window: &gpui::Window, on_top: bool) {
    if let Some(hwnd) = gpui_hwnd(window) {
        unsafe {
            SetWindowPos(
                hwnd as HWND,
                if on_top {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn set_always_on_top(_window: &gpui::Window, _on_top: bool) {}

/// Compute the host-client rectangle reserved for a plugin-owned page.
///
/// Layout mirrors [`shell::Desktop::render`]: 46 logical px title bar, 72 px
/// navigation rail, 32 px status bar, an optional 48 px inspector rail, and an
/// optional open inspector pane overlaying the right side of the content area.
#[cfg(windows)]
pub(crate) fn host_client_rect(
    parent: isize,
    scale_factor: f32,
    nav_logical: f32,
    rail_logical: f32,
    pane_logical: f32,
) -> Option<(i32, i32, i32, i32)> {
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe { GetClientRect(parent as HWND, &mut rect) };
    if ok == 0 {
        return None;
    }
    let client_width = rect.right.saturating_sub(rect.left);
    let client_height = rect.bottom.saturating_sub(rect.top);
    if client_width <= 0 || client_height <= 0 {
        return None;
    }
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let nav = if nav_logical.is_finite() && nav_logical > 0.0 {
        (nav_logical * scale).round() as i32
    } else {
        0
    };
    let title = (46.0 * scale).round() as i32;
    let status = (32.0 * scale).round() as i32;
    let rail = if rail_logical.is_finite() && rail_logical > 0.0 {
        (rail_logical * scale).round() as i32
    } else {
        0
    };
    let pane = if pane_logical.is_finite() && pane_logical > 0.0 {
        (pane_logical * scale).round() as i32
    } else {
        0
    };
    let x = nav;
    let y = title;
    let width = (client_width - nav - rail - pane).max(1);
    let height = (client_height - title - status).max(1);
    Some((x, y, width, height))
}

impl Desktop {
    /// Reclaim Win32 keyboard focus from any embedded `WS_CHILD` plugin window when the user
    /// clicks inside the RustCOM host UI (e.g. right-rail Search / Highlight / Bookmarks),
    /// and notify visible plugin child windows so their GPUI inputs immediately deactivate.
    #[cfg(windows)]
    pub(crate) fn reclaim_host_focus(&self, window: &gpui::Window) {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
            fn SetFocus(hwnd: HWND) -> HWND;
        }
        let Some(parent) = gpui_hwnd(window) else {
            return;
        };
        let parent_hwnd = parent as HWND;
        let visible_ids: Vec<String> = self
            .plugins
            .embedded_visible
            .iter()
            .filter_map(|(id, &vis)| vis.then(|| id.clone()))
            .collect();
        unsafe {
            // Pulse-disable visible cross-process WS_CHILD windows so the Windows kernel
            // synchronously strips hardware keyboard focus from the child process before
            // SetFocus(parent_hwnd), then immediately re-enable so the child stays interactive.
            for id in &visible_ids {
                if let Some(&embedded) = self.plugins.embedded_windows.get(id) {
                    EnableWindow(embedded.child as HWND, 0);
                }
            }
            SetFocus(parent_hwnd);
            for id in &visible_ids {
                if let Some(&embedded) = self.plugins.embedded_windows.get(id) {
                    EnableWindow(embedded.child as HWND, 1);
                    let _ = PostMessageW(
                        embedded.child as HWND,
                        WM_ACTIVATE,
                        WA_INACTIVE as usize,
                        0,
                    );
                }
                if let Some(host) = self.plugins.host.as_ref()
                    && host.ui_running(id)
                {
                    let _ = host.ui_focus(id, false);
                }
            }
        }
    }

    #[cfg(not(windows))]
    pub(crate) fn reclaim_host_focus(&self, _window: &gpui::Window) {}

    /// Page rendered while a plugin-owned native window occupies the tab area.
    pub(super) fn embedded_plugin_view(
        &mut self,
        plugin: Plugin,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_embedded_ui(&plugin);
        let error = self.plugins.ui_runtime_error.clone();
        let ready = self
            .plugins
            .host
            .as_ref()
            .is_some_and(|host| host.ui_running(&plugin.id));
        if let Some(error) = error {
            let id = plugin.id.clone();
            return col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .p_6()
                .gap_3()
                .child(feedback("embedded-plugin-error", Err(error)))
                .child(
                    row().child(Self::segment(
                        cx,
                        SharedString::from(format!("embedded-plugin-retry-{id}")),
                        "重试启动",
                        true,
                        true,
                        move |s, _, cx| {
                            s.plugins.ui_runtime_error = None;
                            s.plugins.embedded_states.remove(&id);
                            s.plugins.embedded_handles.remove(&id);
                            s.plugins.embedded_windows.remove(&id);
                            s.plugins.embedded_rects.remove(&id);
                            s.plugins.embedded_visible.remove(&id);
                            cx.notify();
                        },
                    ))
                    .h(px(32.))
                    .px_3(),
                );
        }
        if !ready {
            return col().flex_1().min_w_0().min_h_0().items_center().justify_center().child(
                muted("正在启动插件自己的窗口…"),
            );
        }
        col().flex_1().min_w_0().min_h_0()
    }

    fn ensure_embedded_ui(&mut self, plugin: &Plugin) {
        let running = self
            .plugins
            .host
            .as_ref()
            .is_some_and(|host| host.ui_running(&plugin.id));
        if !running && self.plugins.ui_runtime_error.is_none() {
            self.plugins.ui_runtime_error = self
                .plugins
                .host
                .as_mut()
                .and_then(|host| host.start_ui(&plugin.id).err());
        }
    }

    fn embedded_highlights_for(&self, plugin: &Plugin) -> Vec<UiHighlightRule> {
        if !plugin.inspector.iter().any(|cap| cap == "highlight") {
            return Vec::new();
        }
        self.colors
            .settings
            .rules
            .iter()
            .filter(|rule| rule.enabled && !rule.pattern.is_empty())
            .map(|rule| UiHighlightRule {
                name: rule.name.clone(),
                pattern: rule.pattern.clone(),
                regex: rule.regex,
                case_sensitive: !rule.ignore_case,
                fg: rule.fg,
                bg: rule.bg,
                bold: rule.bold,
                direction: rule.direction,
            })
            .collect()
    }

    pub(crate) fn embedded_search(
        &self,
        plugin_id: &str,
        request: u64,
        query: String,
        regex: bool,
        case_sensitive: bool,
        direction: Option<bool>,
    ) -> Result<(), String> {
        let Some(host) = self.plugins.host.as_ref() else {
            return Err("插件宿主未就绪".into());
        };
        if !host.ui_running(plugin_id) {
            return Err("插件窗口尚未启动".into());
        }
        host.ui_search(plugin_id, request, query, regex, case_sensitive, direction)
    }

    pub(crate) fn embedded_navigate(&self, plugin_id: &str, target: String) -> Result<(), String> {
        let Some(host) = self.plugins.host.as_ref() else {
            return Err("插件宿主未就绪".into());
        };
        if !host.ui_running(plugin_id) {
            return Err("插件窗口尚未启动".into());
        }
        host.ui_navigate(plugin_id, target)
    }

    /// Build the generic host state pushed to an embedded plugin UI.
    pub(crate) fn embedded_host_state(&self, plugin: &Plugin) -> UiHostState {
        let highlights = self.embedded_highlights_for(plugin);
        let settings = self.resolved_plugin_settings(plugin);
        let light = crate::appearance::is_light();
        if !Self::plugin_requires_serial(plugin) {
            return UiHostState {
                theme: if light {
                    UiThemeMode::Light
                } else {
                    UiThemeMode::Dark
                },
                accent: None,
                connection: None,
                highlights,
                settings,
            };
        }
        let info = self.plugin_port_info(plugin);
        let status = &info.status;
        let status_label = match status {
            Status::Failed(error) => format!("连接异常：{error}"),
            _ => crate::desktop::status_text(
                status,
                info.follow && self.closing,
                info.follow && self.retry.is_some(),
            )
            .to_owned(),
        };
        let tone = if info.connected {
            UiTone::Success
        } else if matches!(status, Status::Failed(_)) {
            UiTone::Danger
        } else if matches!(status, Status::Opening)
            || (info.follow && (self.closing || self.retry.is_some()))
        {
            UiTone::Warning
        } else {
            UiTone::Muted
        };
        let choice = self.plugin_port_choice(&plugin.id);
        let options = self
            .plugin_port_options(&plugin.id)
            .into_iter()
            .take(32)
            .map(|port| {
                let demo = uart::same_port(&port, uart::DEMO);
                let label = if demo {
                    "模拟回环".to_owned()
                } else {
                    self.discovery.label(&port).chars().take(256).collect()
                };
                let selected = matches!(
                    &choice,
                    ports::PortChoice::Port(chosen) if uart::same_port(chosen, &port)
                );
                UiPortOption {
                    port,
                    label,
                    demo,
                    selected,
                }
            })
            .collect();
        let observing = self
            .plugins
            .host
            .as_ref()
            .is_some_and(|host| host.observing(&plugin.id));
        let running = self.plugins.running_for(&plugin.id);
        let generation = self
            .plugin_access_for(&plugin.id)
            .map(|access| access.generation())
            .unwrap_or(0);
        let demo = uart::same_port(&info.port, uart::DEMO);
        let label = if demo {
            "模拟回环".to_owned()
        } else {
            self.discovery.label(&info.port).chars().take(256).collect()
        };
        let shared_note = info.shared_note.map(|note| note.chars().take(256).collect());
        let status: String = status_label.chars().take(128).collect();
        let data_bits = match info.config.bits {
            uart::DataBits::Five => UiDataBits::Five,
            uart::DataBits::Six => UiDataBits::Six,
            uart::DataBits::Seven => UiDataBits::Seven,
            uart::DataBits::Eight => UiDataBits::Eight,
        };
        let parity = match info.config.parity {
            uart::Parity::None => UiParity::None,
            uart::Parity::Odd => UiParity::Odd,
            uart::Parity::Even => UiParity::Even,
        };
        let stop_bits = match info.config.stop {
            uart::StopBits::One => UiStopBits::One,
            uart::StopBits::Two => UiStopBits::Two,
        };
        let flow_control = match info.config.flow {
            uart::FlowControl::None => UiFlowControl::None,
            uart::FlowControl::Hardware => UiFlowControl::Hardware,
            uart::FlowControl::Software => UiFlowControl::Software,
        };
        UiHostState {
            theme: if light {
                UiThemeMode::Light
            } else {
                UiThemeMode::Dark
            },
            accent: None,
            connection: Some(UiConnectionState {
                connected: info.connected,
                status,
                tone,
                port: info.port,
                label,
                baud: info.config.baud,
                data_bits,
                parity,
                stop_bits,
                flow_control,
                follow: info.follow,
                leased: info.leased,
                demo,
                generation,
                observing,
                can_observe: plugin.capabilities.iter().any(|c| c == "serial.observe"),
                running,
                can_control: !self.plugins.busy && !running,
                shared_note,
                options,
                custom_bauds: self.custom_bauds.clone(),
            }),
            highlights,
            settings,
        }
    }

    /// Apply one host-owned capability action requested by an embedded plugin UI.
    pub(crate) fn apply_embedded_host_action(
        &mut self,
        id: &str,
        action: UiHostAction,
        cx: &mut Context<Self>,
    ) -> (bool, String) {
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .cloned()
        else {
            return (false, "插件未启用".into());
        };
        let serial = Self::plugin_requires_serial(&plugin);
        let busy = self.plugins.busy || self.plugins.running_for(id);
        match action {
            UiHostAction::SelectPort { port } => {
                if !serial {
                    return (false, "插件未获串口权限".into());
                }
                if busy {
                    return (false, "插件忙或正在运行，请稍后再试".into());
                }
                match port {
                    None => {
                        if matches!(self.plugin_port_choice(id), ports::PortChoice::Follow) {
                            return (true, "已跟随串口页".into());
                        }
                        self.select_plugin_port(id, None, cx);
                        (true, "已跟随串口页".into())
                    }
                    Some(chosen) => {
                        if chosen.is_empty()
                            || chosen.len() > 512
                            || chosen.chars().any(char::is_control)
                        {
                            return (false, "端口名称无效".into());
                        }
                        let valid = self
                            .plugin_port_options(id)
                            .iter()
                            .any(|option| uart::same_port(option, &chosen));
                        if !valid {
                            return (false, "未找到可选串口".into());
                        }
                        self.select_plugin_port(id, Some(chosen.clone()), cx);
                        (true, format!("已选择 {chosen}"))
                    }
                }
            }
            UiHostAction::ConfigurePort {
                port,
                baud,
                data_bits,
                parity,
                stop_bits,
                flow_control,
                open,
            } => {
                if !serial {
                    return (false, "插件未获串口权限".into());
                }
                if busy {
                    return (false, "插件忙或正在运行，请稍后再试".into());
                }
                let bits = match data_bits {
                    UiDataBits::Five => uart::DataBits::Five,
                    UiDataBits::Six => uart::DataBits::Six,
                    UiDataBits::Seven => uart::DataBits::Seven,
                    UiDataBits::Eight => uart::DataBits::Eight,
                };
                let parity = match parity {
                    UiParity::None => uart::Parity::None,
                    UiParity::Odd => uart::Parity::Odd,
                    UiParity::Even => uart::Parity::Even,
                };
                let stop = match stop_bits {
                    UiStopBits::One => uart::StopBits::One,
                    UiStopBits::Two => uart::StopBits::Two,
                };
                let flow = match flow_control {
                    UiFlowControl::None => uart::FlowControl::None,
                    UiFlowControl::Hardware => uart::FlowControl::Hardware,
                    UiFlowControl::Software => uart::FlowControl::Software,
                };
                let config = Config {
                    port,
                    baud,
                    bits,
                    parity,
                    stop,
                    flow,
                };
                match self.configure_plugin_port(id, config, open, cx) {
                    Ok(message) => (true, message),
                    Err(error) => (false, error),
                }
            }
            UiHostAction::OpenPort => {
                if !serial {
                    return (false, "插件未获串口权限".into());
                }
                if busy {
                    return (false, "插件忙或正在运行，请稍后再试".into());
                }
                let info = self.plugin_port_info(&plugin);
                if info.follow {
                    return (false, "当前跟随串口页，请先在串口页连接".into());
                }
                if info.leased {
                    return (false, "所选端口已打开".into());
                }
                let Some(port) = info.selected_port else {
                    return (false, "未选择串口".into());
                };
                self.plugins.error = None;
                self.open_plugin_port(id, cx);
                match self.plugins.error.clone() {
                    Some(error) => (false, error),
                    None => (true, format!("正在打开 {port}")),
                }
            }
            UiHostAction::ClosePort => {
                if !serial {
                    return (false, "插件未获串口权限".into());
                }
                if busy {
                    return (false, "插件忙或正在运行，请稍后再试".into());
                }
                match self.close_plugin_port(id, cx) {
                    Ok(message) => (true, message),
                    Err(error) => (false, error),
                }
            }
            UiHostAction::ReconnectPort => {
                if !serial {
                    return (false, "插件未获串口权限".into());
                }
                if busy {
                    return (false, "插件忙或正在运行，请稍后再试".into());
                }
                let info = self.plugin_port_info(&plugin);
                if info.follow {
                    return (false, "当前跟随串口页，请在串口页重连".into());
                }
                if !info.leased {
                    return (false, "所选端口尚未打开".into());
                }
                self.plugins.error = None;
                self.reconnect_plugin_port(id, cx);
                match self.plugins.error.clone() {
                    Some(error) => (false, error),
                    None => (true, format!("正在重连 {}", info.port)),
                }
            }
            UiHostAction::ToggleObserver => {
                if !plugin
                    .capabilities
                    .iter()
                    .any(|capability| capability == "serial.observe")
                {
                    return (false, "插件未获只读观察权限".into());
                }
                if self.plugins.busy {
                    return (false, "插件忙，请稍后再试".into());
                }
                let connected = self.plugin_port_info(&plugin).connected;
                let observing = self
                    .plugins
                    .host
                    .as_ref()
                    .is_some_and(|host| host.observing(id));
                if !observing && !connected {
                    return (false, "请先连接串口".into());
                }
                self.plugins.error = None;
                self.toggle_observer(id);
                match self.plugins.error.clone() {
                    Some(error) => (false, error),
                    None if observing => (true, "已停止只读观察".into()),
                    None => (true, "已开始只读观察".into()),
                }
            }
            UiHostAction::CancelCommand => {
                if !self.plugins.running_for(id) {
                    return (true, "当前没有运行中的命令".into());
                }
                self.plugins.cancel_running_for(id);
                (true, "已请求取消当前命令".into())
            }
            UiHostAction::Notify {
                message,
                tone,
                speak,
            } => {
                let text = message.trim();
                if text.is_empty() {
                    return (false, "通知内容不能为空".into());
                }
                let capped: String = text.chars().take(240).collect();
                let label = self
                    .plugins
                    .entries
                    .iter()
                    .find(|plugin| plugin.id == id)
                    .map(|plugin| {
                        plugin
                            .tab
                            .as_deref()
                            .or(plugin.short_name.as_deref())
                            .unwrap_or(&plugin.name)
                            .to_string()
                    })
                    .unwrap_or_else(|| id.to_string());
                self.notify_event("插件", format!("{label} · {capped}"), None);
                if let Some(phrase) = speak.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let spoken = self
                        .plugins
                        .host
                        .as_mut()
                        .is_some_and(|host| host.speak(phrase));
                    if !spoken {
                        play_system_beep(tone);
                    }
                }
                (true, String::new())
            }
            UiHostAction::Bookmark {
                target,
                title,
                preview,
                meta,
            } => {
                let label = self
                    .plugins
                    .entries
                    .iter()
                    .find(|plugin| plugin.id == id)
                    .map(|plugin| {
                        plugin
                            .tab
                            .as_deref()
                            .or(plugin.short_name.as_deref())
                            .unwrap_or(&plugin.name)
                            .to_string()
                    })
                    .unwrap_or_else(|| id.to_string());
                self.add_plugin_mark(
                    id.to_string(),
                    label,
                    target,
                    title,
                    preview,
                    meta,
                );
                (true, String::new())
            }
            UiHostAction::Focus => {
                // Ignore stale Focus IPC if the user clicked inside the host more recently.
                let host_newer = self
                    .plugins
                    .last_host_click
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(120));
                if !host_newer {
                    self.plugins.pending_host_blur = true;
                }
                (true, String::new())
            }
            UiHostAction::LogStart { session, ext } => {
                if !plugin.capabilities.iter().any(|c| c == "logfs") {
                    return (false, "插件未申请 logfs 日志权限".into());
                }
                match self.logfs.start(id, &session, ext.as_deref()) {
                    Ok(path) => {
                        if self.page == Page::History {
                            self.refresh_history(cx);
                        }
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        (true, name)
                    }
                    Err(err) => (false, format!("创建日志失败 · {err}")),
                }
            }
            UiHostAction::LogWrite { session, content } => {
                if !plugin.capabilities.iter().any(|c| c == "logfs") {
                    return (false, "插件未申请 logfs 日志权限".into());
                }
                match self.logfs.write(id, &session, &content) {
                    Ok(_) => (true, String::new()),
                    Err(err) => (false, format!("写入日志失败 · {err}")),
                }
            }
            UiHostAction::LogStop { session } => {
                if !plugin.capabilities.iter().any(|c| c == "logfs") {
                    return (false, "插件未申请 logfs 日志权限".into());
                }
                match self.logfs.stop(id, &session) {
                    Ok(_) => {
                        if self.page == Page::History {
                            self.refresh_history(cx);
                        }
                        (true, "已停止记录".into())
                    }
                    Err(err) => (false, format!("关闭日志失败 · {err}")),
                }
            }
        }
    }

    /// Push changed host capability state to running embedded plugin UIs.
    pub(crate) fn refresh_embedded_states(&mut self, force: &[String]) {
        let embedded: Vec<Plugin> = self
            .plugins
            .entries
            .iter()
            .filter(|plugin| {
                plugin.enabled && plugin.ui_presentation == UiPresentation::EmbeddedWindow
            })
            .cloned()
            .collect();
        let mut updates = Vec::new();
        {
            let Some(host) = self.plugins.host.as_ref() else {
                return;
            };
            for plugin in embedded {
                if !host.ui_running(&plugin.id) {
                    continue;
                }
                let state = self.embedded_host_state(&plugin);
                let forced = force.iter().any(|id| id == &plugin.id);
                if !forced && self.plugins.embedded_states.get(&plugin.id) == Some(&state) {
                    continue;
                }
                updates.push((plugin.id, state));
            }
        }
        let PluginPage {
            host,
            embedded_states,
            ..
        } = &mut self.plugins;
        let Some(host) = host.as_ref() else {
            return;
        };
        for (id, state) in updates {
            if host.ui_host_state(&id, state.clone()).is_ok() {
                embedded_states.insert(id, state);
            }
        }
    }

    /// Synchronize plugin-owned child windows with the current host page and
    /// client rectangle. Runs before the GPUI host lays out its own page so the
    /// final window position matches the reserved tab area.
    pub(crate) fn sync_embedded_windows(
        &mut self,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        {
            let Some(parent) = gpui_hwnd(window) else {
                return;
            };
            let pane = self
                .inspector_pane_width(&self.page, window.viewport_size().width)
                .as_f32();
            let Some(rect) = host_client_rect(
                parent,
                window.scale_factor(),
                self.nav_logical_width(),
                self.rail_logical_width(),
                pane,
            ) else {
                return;
            };
            let active = match &self.page {
                Page::Plugin(id) => Some(id.clone()),
                _ => None,
            };
            let ids: Vec<String> = self.plugins.embedded_handles.keys().cloned().collect();
            for id in ids {
                let Some(&handle) = self.plugins.embedded_handles.get(&id) else {
                    continue;
                };
                if handle == 0 {
                    continue;
                }
                let is_active = active.as_deref() == Some(id.as_str());
                if is_active && !self.plugins.embedded_windows.contains_key(&id) {
                    match EmbeddedWindow::attach(parent, handle) {
                        Ok(embedded) => {
                            self.plugins.embedded_windows.insert(id.clone(), embedded);
                            self.plugins.embedded_rects.remove(&id);
                            self.plugins.embedded_visible.insert(id.clone(), false);
                        }
                        Err(error) => {
                            self.plugins.ui_runtime_error = Some(error);
                            continue;
                        }
                    }
                }
                if is_active {
                    if let Some(&embedded) = self.plugins.embedded_windows.get(&id) {
                        if self.plugins.embedded_rects.get(&id) != Some(&rect) {
                            embedded.resize(rect.0, rect.1, rect.2, rect.3);
                            self.plugins.embedded_rects.insert(id.clone(), rect);
                            if let Some(host) = self.plugins.host.as_ref() {
                                let _ = host.ui_rect(&id, rect.0, rect.1, rect.2, rect.3);
                            }
                        }
                        if self.plugins.embedded_visible.get(&id).copied() != Some(true) {
                            embedded.set_visible(true);
                            self.plugins.embedded_visible.insert(id.clone(), true);
                            if let Some(host) = self.plugins.host.as_ref() {
                                let _ = host.ui_visible(&id, true);
                            }
                        }
                    }
                } else if let Some(&embedded) = self.plugins.embedded_windows.get(&id)
                    && self.plugins.embedded_visible.get(&id).copied().unwrap_or(false)
                {
                    embedded.set_visible(false);
                    self.plugins.embedded_visible.insert(id.clone(), false);
                    if let Some(host) = self.plugins.host.as_ref() {
                        let _ = host.ui_visible(&id, false);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = window;
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::EmbeddedWindow;

    #[test]
    fn rejects_empty_handles() {
        assert!(EmbeddedWindow::attach(0, 1).is_err());
        assert!(EmbeddedWindow::attach(1, 0).is_err());
    }

    #[test]
    fn stores_handles() {
        let window = EmbeddedWindow { parent: 11, child: 22 };
        assert_eq!(window.parent(), 11);
        assert_eq!(window.child(), 22);
    }
}
