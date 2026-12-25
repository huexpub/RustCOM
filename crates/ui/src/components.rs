use super::{Desktop, rgb};
use gpui::{prelude::*, *};
pub(super) const BG: u32 = 0x101317;
pub(super) const PANEL: u32 = 0x171b21;
pub(super) const LINE: u32 = 0x2a3039;
pub(super) const DIM: u32 = 0x95a2b3;
pub(super) const TEXT: u32 = 0xe2e8ef;
pub(super) const GREEN: u32 = 0xa9e876;
pub(super) const BLUE: u32 = 0x76bdff;
pub(super) fn row() -> Div {
    div().flex().items_center().gap_2()
}
pub(super) fn col() -> Div {
    div().flex().flex_col()
}
pub(super) fn muted(s: impl Into<SharedString>) -> Div {
    div()
        .text_color(rgb(DIM))
        .text_size(px(12.))
        .child(s.into())
}
pub(super) fn icon(id: &'static str) -> Svg {
    svg()
        .path(format!("icons/{id}.svg"))
        .size(px(19.))
        .text_color(rgb(DIM))
}

/// Resolve a plugin-declared SVG icon name (manifest `icon`), falling back to
/// the generic extension plug icon when missing or unknown.
pub(super) fn plugin_icon_path(icon: Option<&str>) -> String {
    let name = icon.unwrap_or("plug-zap");
    let path = format!("icons/{name}.svg");
    if matches!(
        gpui::AssetSource::load(&crate::AppAssets, &path),
        Ok(Some(_))
    ) {
        path
    } else {
        "icons/plug-zap.svg".into()
    }
}

/// Build an SVG element for a plugin icon, preferring plugin-bundled `icon_svg`
/// bytes over built-in asset names.
pub(super) fn plugin_icon(icon_svg: Option<&str>, icon: Option<&str>) -> Svg {
    if let Some(raw) = icon_svg.map(str::trim).filter(|s| !s.is_empty()) {
        svg().data(raw.as_bytes())
    } else {
        svg().path(plugin_icon_path(icon))
    }
}

impl Desktop {
    pub(super) fn button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        row()
            .id(id)
            .h(px(30.))
            .px_3()
            .rounded_md()
            .cursor_pointer()
            .justify_center()
            .bg(rgb(if on { 0x2b4028 } else { 0x222832 }))
            .text_color(rgb(if on { GREEN } else { TEXT }))
            .hover(|d| d.bg(rgb(0x364250)).text_color(rgb(TEXT)))
            .child(label.into())
            .on_click(cx.listener(move |s, _, w, cx| {
                action(s, w, cx);
                cx.notify()
            }))
    }
    pub(super) fn segment(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        selected: bool,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let base = row()
            .id(id)
            .h(px(26.))
            .px_2()
            .rounded_md()
            .justify_center()
            .text_size(px(13.))
            .child(label.into());
        if enabled {
            base.cursor_pointer()
                .bg(rgb(if selected { 0x2b4028 } else { 0x222832 }))
                .text_color(rgb(if selected { GREEN } else { TEXT }))
                .hover(|d| d.bg(rgb(0x364250)).text_color(rgb(TEXT)))
                .on_click(cx.listener(move |s, _, w, cx| {
                    action(s, w, cx);
                    cx.notify()
                }))
        } else {
            base.bg(rgb(0x1c222a)).text_color(rgb(0x667382))
        }
    }

    pub(super) fn segment_icon(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        icon_name: &str,
        label: impl Into<SharedString>,
        selected: bool,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let base = row()
            .id(id)
            .h(px(34.))
            .px_2()
            .rounded_md()
            .justify_center()
            .text_size(px(12.))
            .child(svg().path(format!("icons/{icon_name}.svg")).size(px(18.)).mr_1())
            .child(label.into());
        if enabled {
            base.cursor_pointer()
                .bg(rgb(if selected { 0x2b4028 } else { 0x222832 }))
                .text_color(rgb(if selected { GREEN } else { TEXT }))
                .hover(|d| d.bg(rgb(0x364250)).text_color(rgb(TEXT)))
                .on_click(cx.listener(move |s, _, w, cx| {
                    action(s, w, cx);
                    cx.notify()
                }))
        } else {
            base.bg(rgb(0x1c222a)).text_color(rgb(0x667382))
        }
    }
}
