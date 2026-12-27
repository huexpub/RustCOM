use super::*;
use gpui_component::input::Input;
use rustcom_analysis::Bookmarks;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Notices,
    Marks,
    Highlight,
    Find,
    Extensions,
    Runtime,
}
impl Tool {
    fn title(self) -> &'static str {
        match self {
            Self::Notices => "通知",
            Self::Marks => "书签",
            Self::Highlight => "高亮",
            Self::Find => "搜索",
            Self::Extensions => "扩展",
            Self::Runtime => "运行",
        }
    }
}
struct Notice {
    id: u64,
    source: &'static str,
    at: Duration,
    text: String,
    unread: bool,
    anchor: Option<(u64, u64)>,
}
struct Outage {
    id: u64,
    unread: bool,
    since: Instant,
    port: String,
    last_error: String,
    anchor: Option<(u64, u64)>,
}
struct NoticeBubble {
    id: u64,
    until: Instant,
    text: String,
}

#[derive(Default)]
struct NoticeCenter {
    entries: VecDeque<Notice>,
    next_id: u64,
    bubble: Option<NoticeBubble>,
}

impl NoticeCenter {
    fn allocate_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn push(
        &mut self,
        source: &'static str,
        at: Duration,
        text: String,
        anchor: Option<(u64, u64)>,
        show_bubble: bool,
    ) {
        let id = self.allocate_id();
        if show_bubble {
            self.show_bubble(id, text.clone());
        }
        self.entries.push_front(Notice {
            id,
            source,
            at,
            text,
            unread: true,
            anchor,
        });
        self.entries.truncate(100);
    }

    fn show_bubble(&mut self, id: u64, text: String) {
        self.bubble = Some(NoticeBubble {
            id,
            until: Instant::now() + Duration::from_secs(3),
            text,
        });
    }

    fn mark_read(&mut self, id: u64) {
        if let Some(notice) = self.entries.iter_mut().find(|notice| notice.id == id) {
            notice.unread = false;
        }
        if self.bubble.as_ref().is_some_and(|bubble| bubble.id == id) {
            self.bubble = None;
        }
    }

    fn unread_count(&self) -> usize {
        self.entries.iter().filter(|notice| notice.unread).count()
    }

    fn expire_bubble(&mut self, now: Instant) -> bool {
        if self
            .bubble
            .as_ref()
            .is_some_and(|bubble| now >= bubble.until)
        {
            self.bubble = None;
            true
        } else {
            false
        }
    }
}

struct Resize;
impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
struct PluginBookmark {
    id: u64,
    plugin_id: String,
    plugin_label: String,
    target: String,
    title: String,
    preview: String,
    meta: String,
}

pub(super) struct Inspector {
    open: HashMap<Page, Tool>,
    pub(super) hidden: bool,
    width: Pixels,
    started: Instant,
    notices: NoticeCenter,
    outage: Option<Outage>,
    pub(super) capture: u64,
    pub(super) port: String,
    pending_terminal_extensions: bool,
    marks: Bookmarks,
    plugin_marks: VecDeque<PluginBookmark>,
    next_plugin_mark_id: u64,
    edit: Option<u64>,
    note: Entity<InputState>,
}
impl Inspector {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        Self {
            open: HashMap::new(),
            hidden: false,
            width: px(320.),
            started: Instant::now(),
            notices: NoticeCenter::default(),
            outage: None,
            capture: 0,
            port: String::new(),
            pending_terminal_extensions: false,
            marks: Bookmarks::default(),
            plugin_marks: VecDeque::new(),
            next_plugin_mark_id: 1,
            edit: None,
            note: cx.new(|cx| InputState::new(window, cx).placeholder("输入书签备注")),
        }
    }
    fn mark_notice_read(&mut self, id: u64) {
        self.notices.mark_read(id);
        if let Some(outage) = self.outage.as_mut().filter(|outage| outage.id == id) {
            outage.unread = false;
        }
    }

    fn unread_count(&self) -> usize {
        self.notices.unread_count()
            + usize::from(self.outage.as_ref().is_some_and(|outage| outage.unread))
    }

    pub(super) fn notice_summaries(&self) -> Vec<remote::NoticeSummary> {
        let mut out = Vec::new();
        if let Some(outage) = &self.outage {
            out.push(remote::NoticeSummary {
                id: outage.id,
                source: "串口".into(),
                text: format!("{} 断开重连中：{}", outage.port, outage.last_error),
                unread: outage.unread,
            });
        }
        for n in &self.notices.entries {
            out.push(remote::NoticeSummary {
                id: n.id,
                source: n.source.into(),
                text: n.text.clone(),
                unread: n.unread,
            });
        }
        out
    }

    pub(super) fn bookmark_summaries(&self) -> Vec<remote::BookmarkSummary> {
        let mut out = Vec::new();
        for pm in &self.plugin_marks {
            out.push(remote::BookmarkSummary {
                id: pm.id,
                source: pm.plugin_label.clone(),
                title: pm.title.clone(),
                preview: pm.preview.clone(),
            });
        }
        for m in self.marks.iter() {
            let preview = String::from_utf8_lossy(&m.bytes)
                .chars()
                .take(120)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>();
            let title = if m.note.trim().is_empty() {
                format!("{} · {:?} · {:.3}s", m.port, m.dir, m.elapsed.as_secs_f64())
            } else {
                m.note.clone()
            };
            out.push(remote::BookmarkSummary {
                id: m.id,
                source: "串口".into(),
                title,
                preview,
            });
        }
        out
    }
}
impl Desktop {
    /// Reveal the right-side extension tool when detection activates an extension.
    /// If detection happens while another page is open, defer the reveal until the
    /// serial page becomes active so embedded plugin windows keep their geometry.
    pub(crate) fn auto_open_extensions(&mut self) {
        self.inspector.open.insert(Page::Terminal, Tool::Extensions);
        if self.page == Page::Terminal {
            self.inspector.hidden = false;
            self.inspector.pending_terminal_extensions = false;
        } else {
            self.inspector.pending_terminal_extensions = true;
        }
    }

    pub(super) fn reveal_pending_extensions(&mut self) {
        if !self.inspector.pending_terminal_extensions {
            return;
        }
        self.inspector.pending_terminal_extensions = false;
        self.inspector.open.insert(Page::Terminal, Tool::Extensions);
        self.inspector.hidden = false;
    }

    fn show_tool(&mut self, tool: Tool) {
        if self.inspector.open.get(&self.page) == Some(&tool) {
            self.inspector.open.remove(&self.page);
            return;
        }
        self.inspector.open.insert(self.page.clone(), tool);
        if tool == Tool::Notices {
            self.inspector.notices.bubble = None;
        }
    }
    pub(super) fn notify_event(
        &mut self,
        source: &'static str,
        text: String,
        anchor: Option<(u64, u64)>,
    ) {
        let i = &mut self.inspector;
        let show_bubble = i.hidden || i.open.get(&self.page) != Some(&Tool::Notices);
        i.notices
            .push(source, i.started.elapsed(), text, anchor, show_bubble);
    }
    pub(super) fn tick_feedback(&mut self, cx: &mut Context<Self>) {
        if !self.message.is_empty() {
            let text = std::mem::take(&mut self.message);
            self.notify_event("系统", text, None);
            cx.notify();
        }
        if self.inspector.notices.expire_bubble(Instant::now()) {
            cx.notify();
        }
    }
    pub(super) fn connection_feedback(&mut self, previous: &Status) {
        if self.closing
            && self.status == Status::Closed
            && previous != &Status::Closed
            && self.terminal_connected_once
        {
            self.notify_event("串口", format!("{} 已断开", self.config.port), None);
        }
        if previous == &self.status || self.closing {
            return;
        }
        let port = self.config.port.clone();
        match self.status.clone() {
            Status::Connected if self.inspector.outage.is_some() => {
                self.finish_outage("已重新连接")
            }
            Status::Connected => self.notify_event("串口", format!("{port} 已连接"), None),
            Status::Failed(error) => {
                if let Some(outage) = &mut self.inspector.outage {
                    outage.last_error = error;
                } else if self.config.port != uart::DEMO && self.terminal_connected_once {
                    let id = self.inspector.notices.allocate_id();
                    self.inspector.outage = Some(Outage {
                        id,
                        unread: true,
                        port: port.clone(),
                        since: Instant::now(),
                        last_error: error,
                        anchor: self.live_anchor(),
                    });
                    if self.inspector.open.get(&self.page) != Some(&Tool::Notices) {
                        self.inspector
                            .notices
                            .show_bubble(id, format!("{port} 已断开，正在自动重连"));
                    }
                } else {
                    self.notify_event("串口", format!("{port} 连接失败 · {error}"), None);
                }
            }
            _ => {}
        }
    }
    pub(super) fn finish_outage(&mut self, result: &str) {
        if let Some(o) = self.inspector.outage.take() {
            self.inspector.notices.mark_read(o.id);
            self.notify_event(
                "串口",
                format!(
                    "{} {} · 中断 {:.1} 秒",
                    o.port,
                    result,
                    o.since.elapsed().as_secs_f32()
                ),
                o.anchor,
            );
        }
    }
    pub(super) fn marked_hex(
        &self,
        block: &uart::Block,
        encoded: String,
        decode_span: Option<(usize, usize)>,
    ) -> StyledText {
        let mut bookmark_ranges = Vec::<std::ops::Range<usize>>::new();
        if self.binary {
            let block_start = (block.seq, 0usize);
            let block_len = block.bytes.len();
            let mut lens: Vec<(u64, usize)> = Vec::new();
            if let Ok(first) = self.events.binary_search_by_key(&block.seq, |e| e.seq) {
                for event in self.events.range(first..) {
                    if event.seq > block.last_seq() {
                        break;
                    }
                    lens.push((event.seq, event.bytes.len()));
                }
            }
            let last_len = lens.last().map_or(0, |&(_, len)| len);
            let block_end = (block.last_seq(), last_len);
            let offset_in_block = |seq: u64, offset: usize| -> Option<usize> {
                let mut total = 0usize;
                for &(event_seq, event_len) in &lens {
                    if event_seq == seq {
                        return Some(total + offset.min(event_len));
                    }
                    total += event_len;
                }
                None
            };
            for mark in self
                .inspector
                .marks
                .iter()
                .filter(|mark| mark.capture == self.inspector.capture)
            {
                let start_pos = (mark.seq, mark.offset);
                let end_pos = (mark.end.seq, mark.end.offset);
                if start_pos >= block_end || block_start >= end_pos {
                    continue;
                }
                let start = if start_pos <= block_start {
                    0
                } else if let Some(offset) = offset_in_block(mark.seq, mark.offset) {
                    offset.min(block_len)
                } else {
                    continue;
                };
                let end = if end_pos >= block_end {
                    block_len
                } else if let Some(offset) = offset_in_block(mark.end.seq, mark.end.offset) {
                    offset.min(block_len)
                } else {
                    block_len
                };
                if start >= end {
                    continue;
                }
                let start_char = start * 3;
                let end_char = (end * 3 - 1).min(encoded.len());
                if start_char < end_char && end_char <= encoded.len() {
                    bookmark_ranges.push(start_char..end_char);
                }
            }
        }
        bookmark_ranges.sort_unstable_by_key(|range| range.start);
        let mut merged = Vec::<std::ops::Range<usize>>::new();
        for range in bookmark_ranges {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        let decode_range = decode_span.and_then(|(offset, length)| {
            if length == 0 {
                return None;
            }
            let start_char = offset.saturating_mul(3).min(encoded.len());
            let end_char = offset
                .saturating_add(length)
                .saturating_mul(3)
                .saturating_sub(1)
                .min(encoded.len());
            (start_char < end_char).then_some(start_char..end_char)
        });
        let mut highlights: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
        for range in merged {
            if let Some(overlay) = &decode_range
                && range.start < overlay.end
                && overlay.start < range.end
            {
                if range.start < overlay.start {
                    highlights.push((range.start..overlay.start, false));
                }
                if overlay.end < range.end {
                    highlights.push((overlay.end..range.end, false));
                }
            } else {
                highlights.push((range, false));
            }
        }
        if let Some(range) = decode_range {
            highlights.push((range, true));
        }
        highlights.sort_unstable_by_key(|(range, _)| range.start);
        let styles: Vec<_> = highlights
            .into_iter()
            .map(|(range, decode)| {
                (
                    range,
                    if decode {
                        HighlightStyle {
                            color: Some(rgb(0x76bdff).into()),
                            background_color: Some(rgb(0x1b3044).into()),
                            ..Default::default()
                        }
                    } else {
                        HighlightStyle {
                            color: Some(rgb(0xffdb92).into()),
                            background_color: Some(rgb(0x493b22).into()),
                            ..Default::default()
                        }
                    },
                )
            })
            .collect();
        StyledText::new(encoded).with_highlights(styles)
    }
    pub(super) fn add_mark(&mut self, seq: u64, offset: usize, len: usize) {
        let i = &mut self.inspector;
        let text = match i
            .marks
            .add(i.capture, &i.port, &self.events, seq, offset, len)
        {
            Ok(_) => "已添加书签，可在右栏查看".into(),
            Err(e) => e,
        };
        self.notify_event("书签", text, None);
    }

    pub(super) fn add_plugin_mark(
        &mut self,
        plugin_id: String,
        plugin_label: String,
        target: String,
        title: String,
        preview: String,
        meta: String,
    ) {
        let i = &mut self.inspector;
        if let Some(existing) = i
            .plugin_marks
            .iter_mut()
            .find(|m| m.plugin_id == plugin_id && m.target == target)
        {
            existing.title = title;
            existing.preview = preview;
            existing.meta = meta;
            self.notify_event("书签", format!("{plugin_label} · 已更新书签"), None);
            return;
        }
        let id = i.next_plugin_mark_id;
        i.next_plugin_mark_id = i.next_plugin_mark_id.saturating_add(1);
        i.plugin_marks.push_front(PluginBookmark {
            id,
            plugin_id,
            plugin_label: plugin_label.clone(),
            target,
            title,
            preview,
            meta,
        });
        i.plugin_marks.truncate(128);
        self.notify_event("书签", format!("{plugin_label} · 已添加书签"), None);
    }

    pub(super) fn navigate_plugin_target(
        &mut self,
        plugin_id: String,
        target: String,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Plugin(plugin_id.clone()) {
            self.navigate(Page::Plugin(plugin_id.clone()), cx);
        }
        if let Err(err) = self.embedded_navigate(&plugin_id, target) {
            self.message = format!("定位失败：{err}");
        }
    }

    fn page_supports_tool(&self, page: &Page, tool: Tool) -> bool {
        if tool == Tool::Notices {
            return true;
        }
        match page {
            Page::Terminal => match tool {
                Tool::Extensions => !self.archive.replaying() && self.has_extensions(),
                Tool::Notices | Tool::Find | Tool::Runtime | Tool::Highlight | Tool::Marks => true,
            },
            Page::Plugin(id) => {
                let Some(plugin) = self
                    .plugins
                    .entries
                    .iter()
                    .find(|plugin| plugin.enabled && plugin.id == *id)
                else {
                    return false;
                };
                let key = match tool {
                    Tool::Notices => "notice",
                    Tool::Find => "search",
                    Tool::Marks => "bookmark",
                    Tool::Highlight => "highlight",
                    Tool::Extensions => "extensions",
                    Tool::Runtime => "runtime",
                };
                plugin.inspector.iter().any(|cap| cap == key)
            }
            _ => false,
        }
    }
    fn locate(&mut self, capture: u64, seq: u64, cx: &mut Context<Self>) {
        if self.events.binary_search_by_key(&seq, |e| e.seq).is_err() {
            self.message = "原始记录已移出缓存".into();
            return;
        }
        if capture != self.inspector.capture {
            self.message = "原始采集已结束".into();
            return;
        }
        if self.page != Page::Terminal {
            self.navigate(Page::Terminal, cx);
        }
        self.follow = false;
        self.binary = true;
        let Some(block_index) = self.find_block_index(seq) else {
            self.message = "原始记录已移出缓存".into();
            return;
        };
        let block_seq = self.blocks.blocks()[block_index].seq;
        if !self.hex_rows.0.contains(&(block_seq, 0)) {
            self.toggle_detail(block_seq, 0);
        }
        self.hex_scroll.scroll_to_reveal_item(block_index);
    }
    fn jump_button(&self, capture: u64, seq: u64, cx: &Context<Self>) -> Stateful<Div> {
        let live = capture == self.inspector.capture
            && self.events.binary_search_by_key(&seq, |e| e.seq).is_ok();
        Self::segment(
            cx,
            "locate",
            if live { "定位 HEX" } else { "已过期" },
            false,
            live,
            move |s, _, cx| s.locate(capture, seq, cx),
        )
    }
    fn notice_list(&self, cx: &Context<Self>) -> Div {
        let i = &self.inspector;
        let mut list = col().gap_2().child(
            row()
                .child(muted("应用运行时间 · 最近 100 条"))
                .child(div().flex_1())
                .child(Self::segment(
                    cx,
                    "clear-notices",
                    "清空",
                    false,
                    true,
                    |s, _, _| {
                        s.inspector.notices.entries.clear();
                        s.inspector.notices.bubble = None;
                    },
                )),
        );
        if let Some(o) = &i.outage {
            let attempts = self.retry.as_ref().map_or(0, |r| r.attempts);
            let id = o.id;
            list = list.child(
                card()
                    .id(("notice", id))
                    .cursor_pointer()
                    .when(o.unread, |d| d.border_l_2().border_color(rgb(BLUE)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.inspector.mark_notice_read(id);
                        cx.notify();
                    }))
                    .child(format!("{} 正在重连 · 已尝试 {attempts} 次", o.port))
                    .child(muted(o.last_error.clone()))
                    .child(Self::button(
                        cx,
                        "stop",
                        "取消重连",
                        false,
                        |s, _, _| s.toggle(),
                    )),
            );
        } else if i.notices.entries.is_empty() {
            list = list.child(muted("暂无通知"));
        }
        for n in &i.notices.entries {
            let id = n.id;
            let t = n.at.as_secs();
            list = list.child(
                card()
                    .id(("notice", id))
                    .cursor_pointer()
                    .when(n.unread, |d| d.border_l_2().border_color(rgb(BLUE)))
                    .hover(|d| d.bg(rgb(0x222832)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.inspector.mark_notice_read(id);
                        cx.notify();
                    }))
                    .child(
                        row()
                            .child(muted(format!(
                                "{}    {:02}:{:02}:{:02}",
                                n.source,
                                t / 3600,
                                t / 60 % 60,
                                t % 60
                            )))
                            .child(div().flex_1())
                            .when(n.unread, |d| {
                                d.child(
                                    div().text_size(px(11.)).text_color(rgb(BLUE)).child("未读"),
                                )
                            }),
                    )
                    .child(n.text.clone())
                    .when_some(n.anchor, |d, (capture, seq)| {
                        d.child(self.jump_button(capture, seq, cx))
                    }),
            );
        }
        list
    }
    fn mark_list(&self, cx: &Context<Self>) -> Div {
        let mut list = col()
            .gap_2()
            .child(muted("全局书签 · 保留最近 128 条快照 · 仅本次运行"));
        let has_serial = self.inspector.marks.iter().next().is_some();
        let has_plugin = !self.inspector.plugin_marks.is_empty();
        if !has_serial && !has_plugin {
            let hint = if self.page == Page::Terminal {
                "展开日志行，点击「加书签」保存原始数据。"
            } else {
                "在消息卡片上点击「书签」即可保存到此处并随时跳转定位。"
            };
            list = list.child(muted(hint));
            return list;
        }
        // Show plugin bookmarks (active plugin first when viewing a plugin tab).
        let active_plugin = match &self.page {
            Page::Plugin(id) => Some(id.as_str()),
            _ => None,
        };
        let mut ordered_plugin_marks: Vec<&PluginBookmark> =
            self.inspector.plugin_marks.iter().collect();
        if let Some(active_id) = active_plugin {
            ordered_plugin_marks.sort_by_key(|m| usize::from(m.plugin_id != active_id));
        }
        for pm in ordered_plugin_marks {
            let id = pm.id;
            let plugin_id = pm.plugin_id.clone();
            let target = pm.target.clone();
            let copy_text = if pm.preview.is_empty() {
                pm.title.clone()
            } else {
                pm.preview.clone()
            };
            list = list.child(
                card()
                    .id(("plugin-mark", id as usize))
                    .child(
                        row()
                            .gap_1()
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(0x2b4028))
                                    .text_color(rgb(GREEN))
                                    .text_size(px(11.))
                                    .child(pm.plugin_label.clone()),
                            )
                            .when(!pm.meta.is_empty(), |d| d.child(muted(pm.meta.clone()))),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_color(rgb(BLUE))
                            .truncate()
                            .child(pm.title.clone()),
                    )
                    .when(!pm.preview.is_empty(), |d| {
                        d.child(div().truncate().child(pm.preview.clone()))
                    })
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1()
                            .child(Self::segment(
                                cx,
                                SharedString::from(format!("pm-go-{id}")),
                                "定位",
                                false,
                                true,
                                move |s, _, cx| {
                                    s.navigate_plugin_target(
                                        plugin_id.clone(),
                                        target.clone(),
                                        cx,
                                    );
                                },
                            ))
                            .child(Self::segment(
                                cx,
                                SharedString::from(format!("pm-copy-{id}")),
                                "复制",
                                false,
                                true,
                                move |s, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                    s.message = "已复制书签内容".into();
                                },
                            ))
                            .child(Self::segment(
                                cx,
                                SharedString::from(format!("pm-del-{id}")),
                                "删除",
                                false,
                                true,
                                move |s, _, _| {
                                    s.inspector.plugin_marks.retain(|m| m.id != id);
                                },
                            )),
                    ),
            );
        }
        for m in self.inspector.marks.iter() {
            let id = m.id;
            let note = m.note.clone();
            let preview = String::from_utf8_lossy(&m.bytes)
                .chars()
                .take(96)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>();
            let editing = self.inspector.edit == Some(id);
            let mut item = card()
                .id(("mark", id as usize))
                .child(muted(format!(
                    "{} · {:?} · {:.3}s · {} B",
                    m.port,
                    m.dir,
                    m.elapsed.as_secs_f64(),
                    m.bytes.len()
                )))
                .child(div().truncate().child(preview))
                .child(muted(hex(&m.bytes[..m.bytes.len().min(12)])).truncate());
            if editing {
                item = item.child(Input::new(&self.inspector.note));
            } else if !note.is_empty() {
                item = item.child(div().text_color(rgb(GREEN)).child(note.clone()));
            }
            list = list.child(
                item.child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .child(self.jump_button(m.capture, m.seq, cx))
                        .child(Self::segment(
                            cx,
                            "edit",
                            if editing { "保存" } else { "备注" },
                            editing,
                            true,
                            move |s, w, cx| {
                                if editing {
                                    let value = s.inspector.note.read(cx).value().to_string();
                                    s.inspector.marks.set_note(id, value);
                                    s.inspector.edit = None;
                                } else {
                                    s.inspector.note.update(cx, |input, cx| {
                                        input.set_value(note.clone(), w, cx)
                                    });
                                    s.inspector.edit = Some(id);
                                }
                            },
                        ))
                        .child(Self::segment(
                            cx,
                            "copy",
                            "复制 HEX",
                            false,
                            true,
                            move |s, _, cx| {
                                if let Some(mark) = s.inspector.marks.iter().find(|m| m.id == id) {
                                    cx.write_to_clipboard(ClipboardItem::new_string(hex(
                                        &mark.bytes
                                    )));
                                    s.message = "已复制书签快照".into();
                                }
                            },
                        ))
                        .child(Self::segment(
                            cx,
                            "delete",
                            "删除",
                            false,
                            true,
                            move |s, _, _| {
                                s.inspector.marks.remove(id);
                                if s.inspector.edit == Some(id) {
                                    s.inspector.edit = None;
                                }
                            },
                        )),
                ),
            );
        }
        list
    }
}
impl Desktop {
    fn runtime_panel(&self) -> Div {
        let s = &self.stats;
        let mut list = col()
            .gap_2()
            .child(muted("当前进程 · 仅显示调度状态，不改变收发顺序"));
        if self.terminal_session().is_none() {
            list = list.child(card().child(muted(if self.status == Status::Connected {
                "跟随的串口会话已释放。"
            } else {
                "当前串口页未连接；仍可查看独立插件端口。"
            })));
        } else {
            let (state, color) = if s.revoked {
                ("已撤销 · 不再调度", 0xff938b)
            } else if s.restoring {
                ("恢复控制线与波特率", 0xffcf89)
            } else if s.recovering_ms.is_some() {
                ("失败隔离中", 0xffcf89)
            } else if s.write_in_flight {
                ("驱动写入中", BLUE)
            } else if s.active_owner.is_some() {
                ("事务独占", 0xf1c27d)
            } else {
                ("就绪", GREEN)
            };
            let mut current = card()
                .child(
                    row()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("串口调度"))
                        .child(div().flex_1())
                        .child(div().text_color(rgb(color)).child(state)),
                )
                .child(muted(format!(
                    "{} · {}",
                    self.config.port,
                    self.status_label()
                )))
                .child(
                    row().justify_between().child(muted("当前事务")).child(
                        div()
                            .font_family("Consolas")
                            .child(s.active_owner.clone().unwrap_or_else(|| "空闲".into())),
                    ),
                )
                .child(row().justify_between().child(muted("人工 TX 队列")).child(
                    div().font_family("Consolas").child(format!(
                        "{} / {}",
                        s.manual_pending,
                        uart::MAX_MANUAL_QUEUE
                    )),
                ))
                .child(row().justify_between().child(muted("插件等待票据")).child(
                    div().font_family("Consolas").child(format!(
                        "{} / {}",
                        s.tickets_waiting,
                        uart::MAX_TICKET_QUEUE
                    )),
                ));
            if let Some(ms) = s.recovering_ms {
                current = current.child(
                    row()
                        .justify_between()
                        .child(muted("隔离剩余"))
                        .child(div().text_color(rgb(0xffcf89)).child(format!("{ms} ms"))),
                );
            }
            list = list.child(current);
        }
        let snapshots = self.hub.snapshots();
        if !snapshots.is_empty() {
            list = list.child(muted(format!("共享端口 · {} 个活动会话", snapshots.len())));
            for snapshot in snapshots {
                let mut users = Vec::new();
                if snapshot.terminal {
                    users.push("串口".to_string());
                }
                for id in &snapshot.plugins {
                    let name = self
                        .plugins
                        .entries
                        .iter()
                        .find(|plugin| plugin.id == *id)
                        .map(|plugin| {
                            plugin
                                .tab
                                .clone()
                                .unwrap_or_else(|| plugin.name.clone())
                        })
                        .unwrap_or_else(|| id.clone());
                    users.push(name);
                }
                let active = self
                    .terminal_port
                    .as_deref()
                    .is_some_and(|port| uart::same_port(port, &snapshot.config.port));
                let st = &snapshot.stats;
                list = list.child(
                    card()
                        .when(active, |d| d.border_1().border_color(rgb(GREEN)))
                        .child(
                            row()
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_color(rgb(if snapshot.status == Status::Connected {
                                            GREEN
                                        } else {
                                            DIM
                                        }))
                                        .child(snapshot.config.port.clone()),
                                )
                                .child(div().flex_1())
                                .child(muted(crate::desktop::status_text(
                                    &snapshot.status,
                                    false,
                                    false,
                                ))),
                        )
                        .child(muted(format!("消费者 {}", users.join("、"))))
                        .child(muted(format!(
                            "事务 {} · 人工 {} · 票据 {}",
                            st.active_owner.as_deref().unwrap_or("空闲"),
                            st.manual_pending,
                            st.tickets_waiting
                        ))),
                );
            }
        }
        list
    }
}

fn card() -> Div {
    col()
        .gap_2()
        .p_3()
        .rounded_md()
        .bg(rgb(BG))
        .text_size(px(13.))
        .flex_shrink_0()
}

impl Desktop {
    /// Width in logical pixels occupied by an open inspector pane for `page`.
    /// An overlay pane still covers the same strip on the right of `middle`, so
    /// embedded plugin windows reserve it either way.
    pub(super) fn inspector_pane_width(&self, page: &Page, viewport: Pixels) -> Pixels {
        let open = self
            .inspector
            .open
            .get(page)
            .copied()
            .filter(|t| !self.inspector.hidden && self.page_supports_tool(page, *t));
        if open.is_none() {
            return px(0.);
        }
        let reserve = if self.page == Page::Terminal && self.panel != SerialPanel::Expanded {
            px(810.)
        } else {
            px(1060.)
        };
        let overlay = viewport < reserve + px(280.);
        let limit = if overlay {
            px(520.)
        } else {
            (viewport - reserve).min(px(520.))
        };
        self.inspector.width.min(limit).max(px(0.))
    }

    pub(super) fn with_inspector(
        &mut self,
        middle: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let hidden = self.inspector.hidden;
        let pane_width = self.inspector.width;
        let open = self
            .inspector
            .open
            .get(&self.page)
            .copied()
            .filter(|t| !hidden && self.page_supports_tool(&self.page, *t));
        let unread = self.inspector.unread_count();
        let marks_count = self.inspector.marks.iter().count() + self.inspector.plugin_marks.len();
        let bubble_present = self.inspector.notices.bubble.is_some();
        let bubble = self
            .inspector
            .notices
            .bubble
            .as_ref()
            .map(|bubble| (bubble.id, bubble.text.clone()));
        let icon_only = self.icon_only_menu;
        let mut rail = col()
            .id("inspector-rail")
            .overflow_y_scroll()
            .w(if icon_only { px(38.) } else { px(48.) })
            .flex_shrink_0()
            .pt_2()
            .gap(if icon_only { px(6.) } else { px(8.) })
            .items_center()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE));
        for (tool, image, badge) in [
            (Tool::Notices, "bell", unread),
            (Tool::Find, "search", 0),
            (Tool::Extensions, "plug-zap", 0),
            (Tool::Runtime, "activity", 0),
            (Tool::Highlight, "highlighter", 0),
            (Tool::Marks, "bookmark", marks_count),
        ] {
            if !self.page_supports_tool(&self.page, tool) {
                continue;
            }
            let active = open == Some(tool);
            let tip = SharedString::from(if badge > 0 {
                format!("{} ({badge})", tool.title())
            } else {
                tool.title().to_string()
            });
            rail = rail.child(
                col()
                    .id(tool.title())
                    .items_center()
                    .justify_center()
                    .w(if icon_only { px(32.) } else { px(42.) })
                    .when(icon_only, |d| d.h(px(34.)))
                    .when(!icon_only, |d| d.py_2().gap_1())
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(0x2b4028)))
                    .when(
                        tool == Tool::Notices && !active && bubble_present,
                        |d| d.bg(rgb(0x25313a)),
                    )
                    .hover(|d| d.bg(rgb(LINE)))
                    .child(
                        div()
                            .relative()
                            .w(if icon_only { px(28.) } else { px(38.) })
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(image).text_color(rgb(if active { GREEN } else { TEXT })))
                            .when((tool == Tool::Notices || icon_only) && badge > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-5.))
                                        .right_0()
                                        .min_w(px(15.))
                                        .h(px(15.))
                                        .px_1()
                                        .rounded_full()
                                        .bg(rgb(0x2b4028))
                                        .text_color(rgb(GREEN))
                                        .text_size(px(10.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(badge.to_string()),
                                )
                            }),
                    )
                    .when(!icon_only, |d| d.child(muted(tool.title())))
                    .when(!icon_only && tool != Tool::Notices && badge > 0, |d| {
                        d.child(muted(badge.to_string()).text_color(rgb(GREEN)))
                    })
                    .when(icon_only, |d| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.show_tool(tool);
                        cx.notify();
                    })),
            );
        }
        let width = window.viewport_size().width;
        let reserve = if self.page == Page::Terminal && self.panel != SerialPanel::Expanded {
            px(810.)
        } else {
            px(1060.)
        };
        let overlay = width < reserve + px(280.);
        let limit = if overlay {
            px(520.)
        } else {
            (width - reserve).min(px(520.))
        };
        let mut content = middle.relative().min_w_0();
        if let Some(tool) = open {
            let list = match tool {
                Tool::Notices => self.notice_list(cx),
                Tool::Marks => self.mark_list(cx),
                Tool::Highlight => self.rule_panel(cx),
                Tool::Find => self.find_panel(cx),
                Tool::Extensions => self.extension_panel(window, cx),
                Tool::Runtime => self.runtime_panel(),
            };
            let pane = div()
                .flex()
                .h_full()
                .w(pane_width.min(limit))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .occlude()
                .capture_any_mouse_down(cx.listener(|s, ev: &MouseDownEvent, window, cx| {
                    if ev.button == MouseButton::Right {
                        cx.stop_propagation();
                        return;
                    }
                    s.plugins.last_host_click = Some(std::time::Instant::now());
                    s.plugins.pending_host_blur = false;
                    s.reclaim_host_focus(window);
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(|_, _, window, cx| {
                    if !window.default_prevented() {
                        window.blur(cx);
                        cx.notify();
                    }
                }))
                .when(overlay, |d| d.absolute().right_0().top_0().shadow_lg())
                .child(
                    div()
                        .id("resize-inspector")
                        .cursor_col_resize()
                        .w(px(5.))
                        .h_full()
                        .bg(rgb(LINE))
                        .hover(|d| d.bg(rgb(GREEN)))
                        .on_drag(Resize, |_, _, _, cx| cx.new(|_| Resize))
                        .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<Resize>, w, cx| {
                            s.inspector.width =
                                (w.viewport_size().width - e.event.position.x - px(46.))
                                    .clamp(px(280.), limit);
                            cx.notify();
                        })),
                )
                .child({
                    let extension_tool = tool == Tool::Extensions;
                    let mut pane = col().flex_1().min_w_0();
                    if !extension_tool {
                        pane = pane.child(
                            row()
                                .p_3()
                                .child(tool.title())
                                .child(div().flex_1())
                                .child(Self::segment(
                                    cx,
                                    "hide-tool",
                                    "收起",
                                    false,
                                    true,
                                    move |s, _, _| s.show_tool(tool),
                                )),
                        );
                    }
                    pane.child(if extension_tool {
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(list)
                            .into_any_element()
                    } else {
                        div()
                            .id(("tool-scroll", tool as usize))
                            .flex_1()
                            .min_h_0()
                            .px_2()
                            .pb_2()
                            .overflow_y_scroll()
                            .child(list)
                            .into_any_element()
                    })
                });
            content = content.child(pane);
        }
        let native_plugin = matches!(&self.page, Page::Plugin(id) if self.plugins.embedded_windows.contains_key(id));
        if let Some((id, text)) = bubble {
            // Native plugin child windows cover the host's GPUI content. Keep the
            // badge visible there and draw the bubble whenever host space is available.
            if !native_plugin || open.is_some() {
                content = content.child(
                    row()
                        .id("feedback")
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .occlude()
                        .shadow_lg()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(LINE))
                        .bg(rgb(0x222832))
                        .max_w(if native_plugin {
                            pane_width.min(limit) - px(16.)
                        } else {
                            px(360.)
                        })
                        .gap(px(6.))
                        .pl(px(10.))
                        .pr(px(6.))
                        .py(px(6.))
                        .child(icon("bell").size(px(14.)).text_color(rgb(BLUE)).flex_shrink_0())
                        .child(
                            div()
                                .id("view-notice-bubble")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(TEXT))
                                .cursor_pointer()
                                .child(text)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.inspector.mark_notice_read(id);
                                    s.inspector.open.insert(s.page.clone(), Tool::Notices);
                                    cx.notify();
                                })),
                        )
                        .child(
                            row()
                                .id("dismiss")
                                .size(px(20.))
                                .flex_shrink_0()
                                .rounded_sm()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(LINE)))
                                .child(icon("x").size(px(12.)).text_color(rgb(DIM)))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.inspector.notices.bubble = None;
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(content)
            .when(!hidden, |d| d.child(rail))
    }
}

#[cfg(test)]
mod notice_tests {
    use super::*;

    #[core::prelude::v1::test]
    fn dismissing_or_expiring_a_bubble_preserves_unread_notices() {
        let mut notices = NoticeCenter::default();
        notices.push("串口", Duration::ZERO, "first".into(), None, true);
        let first = notices.entries.front().unwrap().id;
        notices.push("系统", Duration::ZERO, "second".into(), None, true);
        let second = notices.entries.front().unwrap().id;
        assert_eq!(notices.unread_count(), 2);
        assert!(notices.expire_bubble(Instant::now() + Duration::from_secs(4)));
        assert_eq!(notices.unread_count(), 2);
        notices.mark_read(first);
        assert_eq!(notices.unread_count(), 1);
        notices.mark_read(first);
        assert_eq!(notices.unread_count(), 1);
        notices.mark_read(second);
        assert_eq!(notices.unread_count(), 0);
    }

    #[core::prelude::v1::test]
    fn ids_survive_new_entries_and_the_history_is_bounded() {
        let mut notices = NoticeCenter::default();
        notices.push("系统", Duration::ZERO, "first".into(), None, false);
        let first = notices.entries.front().unwrap().id;
        for index in 0..100 {
            notices.push("系统", Duration::ZERO, index.to_string(), None, false);
        }
        assert_eq!(notices.entries.len(), 100);
        assert_eq!(notices.unread_count(), 100);
        notices.mark_read(first);
        assert_eq!(notices.unread_count(), 100);
        assert!(notices.bubble.is_none());
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn smoke_open_extensions(&mut self) {
        self.show_tool(Tool::Extensions);
    }
    pub(super) fn smoke_extensions_open(&self) -> bool {
        !self.inspector.hidden
            && self.inspector.open.get(&Page::Terminal) == Some(&Tool::Extensions)
    }
    pub(super) fn smoke_find(&mut self) {
        self.show_tool(Tool::Find);
    }
    pub(super) fn smoke_highlight(&mut self) {
        self.show_tool(Tool::Highlight);
    }
    pub(super) fn smoke_mark(&mut self, cx: &mut Context<Self>) {
        let seq = self.events[0].seq;
        self.add_mark(seq, 0, self.events[0].bytes.len());
        let mark = self.inspector.marks.iter().next().unwrap();
        assert_eq!(mark.bytes, &*self.events[0].bytes);
        self.locate(mark.capture, seq, cx);
        assert!(self.binary && !self.follow && self.hex_rows.0.contains(&(seq, 0)));
        self.show_tool(Tool::Marks);
    }
    pub(super) fn smoke_notices(&mut self) {
        let previous = self.inspector.notices.entries.len();
        let port = self.config.port.clone();
        self.config.port = "TEST".into();
        self.status = Status::Failed("unplugged".into());
        self.connection_feedback(&Status::Connected);
        self.connection_feedback(&Status::Opening);
        assert!(self.inspector.outage.is_some());
        assert_eq!(self.inspector.notices.entries.len(), previous);
        self.config.port = port;
        self.status = Status::Connected;
        self.connection_feedback(&Status::Opening);
        assert!(self.inspector.outage.is_none());
        assert_eq!(self.inspector.notices.entries.len(), previous + 1);
        let id = self.inspector.notices.entries.front().unwrap().id;
        let count = self.inspector.unread_count();
        self.show_tool(Tool::Notices);
        assert_eq!(self.inspector.unread_count(), count);
        self.inspector.mark_notice_read(id);
        assert_eq!(self.inspector.unread_count(), count - 1);
    }
    pub(super) fn smoke_snapshot(&mut self, cx: &mut Context<Self>) {
        let mark = self.inspector.marks.iter().next().unwrap();
        assert_ne!(mark.capture, self.inspector.capture);
        let (capture, seq) = (mark.capture, mark.seq);
        // A new capture starts its sequence at zero and can reuse a bookmark's ID.
        assert!(self.events.is_empty());
        self.events
            .push_back(Event::recorded(seq, Duration::ZERO, Direction::Rx, b"new"));
        self.locate(capture, seq, cx);
        assert_eq!(self.message, "原始采集已结束");
        self.events.clear();
        self.message.clear();
        assert!(self.follow && self.hex_rows.0.is_empty());
        self.show_tool(Tool::Notices);
    }
}
