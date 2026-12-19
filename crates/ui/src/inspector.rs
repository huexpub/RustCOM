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
    source: &'static str,
    at: Duration,
    text: String,
    unread: bool,
    anchor: Option<(u64, u64)>,
}
struct Outage {
    since: Instant,
    port: String,
    last_error: String,
    anchor: Option<(u64, u64)>,
}
struct Resize;
impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
pub(super) struct Inspector {
    open: HashMap<Page, Tool>,
    pub(super) hidden: bool,
    width: Pixels,
    started: Instant,
    notices: VecDeque<Notice>,
    outage: Option<Outage>,
    toast: Option<(Instant, String)>,
    pub(super) capture: u64,
    pub(super) port: String,
    marks: Bookmarks,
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
            notices: VecDeque::new(),
            outage: None,
            toast: None,
            capture: 0,
            port: String::new(),
            marks: Bookmarks::default(),
            edit: None,
            note: cx.new(|cx| InputState::new(window, cx).placeholder("输入书签备注")),
        }
    }
    fn read(&mut self) {
        for n in &mut self.notices {
            n.unread = false;
        }
    }
    fn toast(&mut self, text: String) {
        self.toast = Some((Instant::now() + Duration::from_secs(3), text));
    }
}
impl Desktop {
    fn show_tool(&mut self, tool: Tool) {
        if self.inspector.open.get(&self.page) == Some(&tool) {
            self.inspector.open.remove(&self.page);
            return;
        }
        self.inspector.open.insert(self.page.clone(), tool);
        if tool == Tool::Notices {
            self.inspector.read();
            self.inspector.toast = None;
        }
    }
    pub(super) fn notify_event(
        &mut self,
        source: &'static str,
        text: String,
        anchor: Option<(u64, u64)>,
    ) {
        let i = &mut self.inspector;
        let unread = i.hidden || i.open.get(&self.page) != Some(&Tool::Notices);
        if unread {
            i.toast(text.clone());
        }
        i.notices.push_front(Notice {
            source,
            at: i.started.elapsed(),
            text,
            unread,
            anchor,
        });
        i.notices.truncate(100);
    }
    pub(super) fn tick_feedback(&mut self, cx: &mut Context<Self>) {
        if !self.inspector.hidden
            && self.inspector.open.get(&self.page) == Some(&Tool::Notices)
            && self.inspector.notices.iter().any(|n| n.unread)
        {
            self.inspector.read();
            cx.notify();
        }
        if !self.message.is_empty() {
            self.inspector.toast(std::mem::take(&mut self.message));
            cx.notify();
        }
        if self
            .inspector
            .toast
            .as_ref()
            .is_some_and(|(until, _)| Instant::now() >= *until)
        {
            self.inspector.toast = None;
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
                    self.inspector.outage = Some(Outage {
                        port: port.clone(),
                        since: Instant::now(),
                        last_error: error,
                        anchor: self.live_anchor(),
                    });
                    self.inspector.toast(format!("{port} 已断开，正在自动重连"));
                } else {
                    self.notify_event("串口", format!("{port} 连接失败 · {error}"), None);
                }
            }
            _ => {}
        }
    }
    pub(super) fn finish_outage(&mut self, result: &str) {
        if let Some(o) = self.inspector.outage.take() {
            self.inspector.toast = None;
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
    pub(super) fn marked_hex(&self, seq: u64, encoded: String) -> StyledText {
        let mut ranges = Vec::<std::ops::Range<usize>>::new();
        if self.binary {
            for m in
                self.inspector.marks.iter().filter(|m| {
                    m.capture == self.inspector.capture && m.seq <= seq && seq <= m.end.seq
                })
            {
                let start = if seq == m.seq { m.offset * 3 } else { 0 };
                let end = if seq == m.end.seq {
                    m.end.offset * 3 - 1
                } else {
                    encoded.len()
                };
                if start < end && end <= encoded.len() {
                    ranges.push(start..end);
                }
            }
        }
        ranges.sort_unstable_by_key(|r| r.start);
        let mut merged = Vec::<std::ops::Range<usize>>::new();
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        StyledText::new(encoded).with_highlights(merged.into_iter().map(|range| {
            (
                range,
                HighlightStyle {
                    color: Some(rgb(0xffdb92).into()),
                    background_color: Some(rgb(0x493b22).into()),
                    ..Default::default()
                },
            )
        }))
    }
    pub(super) fn add_mark(&mut self, seq: u64, offset: usize, len: usize) {
        let i = &mut self.inspector;
        match i
            .marks
            .add(i.capture, &i.port, &self.events, seq, offset, len)
        {
            Ok(_) => i.toast("已添加书签，可在右栏查看".into()),
            Err(e) => i.toast(e),
        }
    }
    fn locate(&mut self, capture: u64, seq: u64, cx: &mut Context<Self>) {
        let Ok(index) = self.events.binary_search_by_key(&seq, |e| e.seq) else {
            self.message = "原始记录已移出缓存".into();
            return;
        };
        if capture != self.inspector.capture {
            self.message = "原始采集已结束".into();
            return;
        }
        if self.page != Page::Terminal {
            self.navigate(Page::Terminal, cx);
        }
        self.follow = false;
        self.binary = true;
        if !self.hex_rows.0.contains(&(seq, 0)) {
            self.toggle_detail(seq, 0);
        }
        self.hex_scroll.scroll_to_reveal_item(index);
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
                    |s, _, _| s.inspector.notices.clear(),
                )),
        );
        if let Some(o) = &i.outage {
            let attempts = self.retry.as_ref().map_or(0, |r| r.attempts);
            list = list.child(
                card()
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
        } else if i.notices.is_empty() {
            list = list.child(muted("暂无通知"));
        }
        for (index, n) in i.notices.iter().enumerate() {
            let t = n.at.as_secs();
            list = list.child(
                card()
                    .id(("notice", index))
                    .child(muted(format!(
                        "{}    {:02}:{:02}:{:02}",
                        n.source,
                        t / 3600,
                        t / 60 % 60,
                        t % 60
                    )))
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
            .child(muted("保留最近 128 条快照 · 仅本次运行"));
        if self.inspector.marks.iter().next().is_none() {
            list = list.child(muted("展开日志行，点击「加书签」保存原始数据。"));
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
                        .map(|plugin| plugin.tab.clone())
                        .filter(|tab| !tab.trim().is_empty())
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
    pub(super) fn with_inspector(&self, middle: Div, window: &Window, cx: &Context<Self>) -> Div {
        let i = &self.inspector;
        let has_ext =
            self.page == Page::Terminal && !self.archive.replaying() && self.has_extensions();
        let open = i
            .open
            .get(&self.page)
            .copied()
            .filter(|t| !i.hidden && (*t != Tool::Extensions || has_ext));
        let unread =
            i.notices.iter().filter(|n| n.unread).count() + usize::from(i.outage.is_some());
        let mut rail = col()
            .id("inspector-rail")
            .overflow_y_scroll()
            .w(px(48.))
            .flex_shrink_0()
            .pt_2()
            .gap_2()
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
            (Tool::Marks, "bookmark", i.marks.iter().count()),
        ] {
            if tool == Tool::Extensions && !has_ext {
                continue;
            }
            if tool != Tool::Notices && self.page != Page::Terminal {
                continue;
            }
            let active = open == Some(tool);
            rail = rail.child(
                col()
                    .id(tool.title())
                    .items_center()
                    .w(px(42.))
                    .py_2()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(0x2b4028)))
                    .hover(|d| d.bg(rgb(LINE)))
                    .child(icon(image).text_color(rgb(if active { GREEN } else { TEXT })))
                    .child(muted(tool.title()))
                    .when(badge > 0, |d| {
                        d.child(muted(badge.to_string()).text_color(rgb(GREEN)))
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
                Tool::Extensions => self.extension_panel(cx),
                Tool::Runtime => self.runtime_panel(),
            };
            let pane = div()
                .flex()
                .h_full()
                .w(i.width.min(limit))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .occlude()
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
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(row().p_3().child(tool.title()).child(div().flex_1()).child(
                            Self::segment(
                                cx,
                                "hide-tool",
                                "收起",
                                false,
                                true,
                                move |s, _, _| s.show_tool(tool),
                            ),
                        ))
                        .child(
                            div()
                                .id(("tool-scroll", tool as usize))
                                .flex_1()
                                .min_h_0()
                                .px_2()
                                .pb_2()
                                .overflow_y_scroll()
                                .child(list),
                        ),
                );
            content = content.child(pane);
        }
        if let Some((_, text)) = &i.toast {
            content = content.child(
                row()
                    .id("feedback")
                    .absolute()
                    .bottom(px(14.))
                    .right(px(14.))
                    .occlude()
                    .shadow_lg()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(0x25313a))
                    .max_w(px(440.))
                    .px_3()
                    .py_2()
                    .child(div().min_w_0().child(text.clone()))
                    .child(Self::segment(
                        cx,
                        "dismiss",
                        "×",
                        false,
                        true,
                        |s, _, _| s.inspector.toast = None,
                    )),
            );
        }
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(content)
            .when(!i.hidden, |d| d.child(rail))
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn smoke_open_extensions(&mut self) {
        self.show_tool(Tool::Extensions);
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
        let previous = self.inspector.notices.len();
        let port = self.config.port.clone();
        self.config.port = "TEST".into();
        self.status = Status::Failed("unplugged".into());
        self.connection_feedback(&Status::Connected);
        self.connection_feedback(&Status::Opening);
        assert!(self.inspector.outage.is_some());
        assert_eq!(self.inspector.notices.len(), previous);
        self.config.port = port;
        self.status = Status::Connected;
        self.connection_feedback(&Status::Opening);
        assert!(self.inspector.outage.is_none());
        assert_eq!(self.inspector.notices.len(), previous + 1);
        self.show_tool(Tool::Notices);
        assert!(self.inspector.notices.iter().all(|n| !n.unread));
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
