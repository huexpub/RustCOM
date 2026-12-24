use super::*;

#[derive(Default)]
pub(super) struct Archive {
    files: Vec<SessionFile>,
    scanning: bool,
    replay: Option<Replay>,
    serial: u64,
    loading: bool,
    request_id: u64,
}
struct Replay {
    path: PathBuf,
    offsets: Vec<u64>,
    next: Option<u64>,
    live: VecDeque<Event>,
    capture: u64,
    port: String,
    follow: bool,
    binary: bool,
    time_mode: log_time::TimeMode,
    idle_ms: u64,
    highlight: rustcom_analysis::highlight::Settings,
    meta: Option<capture::Meta>,
}
impl Archive {
    pub(super) fn live_binary(&self, current: bool) -> bool {
        self.replay.as_ref().map_or(current, |r| r.binary)
    }
    pub(super) fn replaying(&self) -> bool {
        self.replay.is_some()
    }
    pub(super) fn buffer_live(&mut self, events: &[Event]) -> Option<usize> {
        let live = &mut self.replay.as_mut()?.live;
        live.extend(events.iter().cloned());
        let removed = live.len().saturating_sub(uart::LIMIT);
        live.drain(..removed);
        Some(removed)
    }
}
struct SessionFile {
    path: PathBuf,
    port: String,
    size: u64,
    modified: Option<std::time::SystemTime>,
}
fn file_size(size: u64) -> String {
    match size {
        0..=1023 => format!("{size} B"),
        1024..=1048575 => format!("{:.1} KiB", size as f64 / 1024.),
        _ => format!("{:.1} MiB", size as f64 / 1048576.),
    }
}
fn list_files(dir: &std::path::Path) -> io::Result<Vec<SessionFile>> {
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("log") || ext.eq_ignore_ascii_case(capture::RCOMLOG_EXT)
            })
            && entry.file_type()?.is_file()
        {
            let Ok(meta) = entry.metadata() else { continue };
            let port = capture::port(&path).unwrap_or_else(|_| "无法读取".into());
            files.push(SessionFile {
                path,
                port,
                size: meta.len(),
                modified: meta.modified().ok(),
            });
        }
    }
    files.sort_unstable_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.path.cmp(&a.path))
    });
    Ok(files)
}
fn filename(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn backfill_char_us(events: &mut VecDeque<Event>, fallback: u32) {
    for event in events {
        if event.dir == Direction::Rx && event.char_us() == 0 {
            event.set_char_us(fallback);
        }
    }
}
impl Desktop {
    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        if self.archive.scanning {
            return;
        }
        let Some(dir) = self.recording.dir.clone() else {
            return;
        };
        self.archive.scanning = true;
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { list_files(&dir) })
                .await;
            let _ = weak.update(cx, |s, cx| {
                s.archive.scanning = false;
                match result {
                    Ok(files) => s.archive.files = files,
                    Err(e) => s.message = format!("读取历史目录失败 · {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn replay_path(&self) -> Option<&PathBuf> {
        self.archive.replay.as_ref().map(|r| &r.path)
    }
    pub(super) fn import_log(&mut self, cx: &mut Context<Self>) {
        let directory = self.recording.dir.clone().or_else(preferences::root);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("导入 RustCOM 日志（.rcomlog / .log）".into()),
        });
        let _ = directory;
        cx.spawn(async move |weak, cx| {
            let selection = picker.await;
            let _ = weak.update(cx, |s, cx| match selection {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(path) = paths.pop() {
                        let valid_ext = path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| {
                                ext.eq_ignore_ascii_case(capture::RCOMLOG_EXT)
                                    || ext.eq_ignore_ascii_case("log")
                            });
                        if !valid_ext {
                            s.message = "请选择 .rcomlog 或 .log 日志文件".into();
                        } else {
                            s.request_page(path, vec![0], cx);
                        }
                        cx.notify();
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => {
                    s.message = format!("无法打开文件选择器 · {e}");
                    cx.notify();
                }
                Err(_) => {
                    s.message = "无法打开文件选择器".into();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn open_history_dir(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = &self.recording.dir else {
            self.message = "个人目录不可用".into();
            return;
        };
        match std::fs::create_dir_all(dir) {
            Ok(()) => cx.open_with_system(dir),
            Err(e) => self.message = format!("无法打开日志目录 · {e}"),
        }
    }
    pub(super) fn request_page(
        &mut self,
        path: PathBuf,
        offsets: Vec<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.archive.loading {
            return;
        }
        self.archive.loading = true;
        self.archive.request_id += 1;
        let request_id = self.archive.request_id;
        let offset = *offsets.last().unwrap();
        let source = self.page.clone();
        cx.spawn(async move |weak, cx| {
            let (path, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = capture::load(&path, offset);
                    (path, result)
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                if !s.archive.loading || s.archive.request_id != request_id {
                    return;
                }
                s.archive.loading = false;
                if s.page == source {
                    match result {
                        Ok(chunk) => s.show_chunk(path, offsets, chunk),
                        Err(e) => s.message = format!("无法读取历史 · {e}"),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Saved port profile supplies an approximate character time when replaying
    /// capture files from before events carried per-read line timing.
    fn saved_char_us(&self, port: &str) -> u32 {
        self.profiles
            .values()
            .find(|config| uart::same_port(&config.port, port))
            .or_else(|| uart::same_port(&self.config.port, port).then_some(&self.config))
            .map(|config| config.char_us())
            .unwrap_or(0)
    }
    fn show_chunk(&mut self, path: PathBuf, offsets: Vec<u64>, mut chunk: capture::Chunk) {
        if chunk.events.is_empty() {
            self.message = "没有完整的收发记录".into();
            return;
        }
        let fallback = self.saved_char_us(&chunk.port);
        if fallback > 0 {
            backfill_char_us(&mut chunk.events, fallback);
        }
        let replay = self.archive.replay.get_or_insert_with(|| Replay {
            path: PathBuf::new(),
            offsets: Vec::new(),
            next: None,
            live: std::mem::take(&mut self.events),
            capture: self.inspector.capture,
            port: self.inspector.port.clone(),
            follow: self.follow,
            binary: self.binary,
            time_mode: self.time_mode,
            idle_ms: self.idle_ms,
            highlight: self.colors.settings.clone(),
            meta: None,
        });
        let is_new_file = replay.path != path;
        if is_new_file {
            // Keep offline bookmarks distinct from the live session's sequence numbers.
            self.archive.serial += 1;
            self.inspector.capture = u64::MAX - self.archive.serial;
            replay.meta = chunk.meta.clone();
        }
        replay.path = path;
        replay.offsets = offsets;
        replay.next = chunk.next;
        let apply_meta = is_new_file.then(|| chunk.meta.clone()).flatten();
        let restore_defaults = if is_new_file && apply_meta.is_none() {
            Some((replay.time_mode, replay.idle_ms, replay.highlight.clone()))
        } else {
            None
        };
        self.inspector.port = chunk.port;
        self.follow = false;
        self.page = Page::Terminal;
        if let Some(meta) = apply_meta {
            self.binary = meta.binary;
            self.time_mode = meta.time_mode;
            self.idle_ms = meta.idle_ms;
            if let Err(e) = self.preview_colors(meta.highlight) {
                self.message = format!("快照高亮规则无效，已沿用当前配色 · {e}");
            }
        } else if let Some((time_mode, idle_ms, highlight)) = restore_defaults {
            self.time_mode = time_mode;
            self.idle_ms = idle_ms;
            let _ = self.preview_colors(highlight);
        }
        self.replace_view(chunk.events);
        if chunk.truncated {
            self.message = "日志末尾不完整，已显示完整记录".into();
        }
    }
    fn replace_view(&mut self, events: VecDeque<Event>) {
        self.clear_log();
        self.events = events;
        self.rebuild_blocks();
        self.refresh_colors();
        if self.follow {
            self.hex_scroll.scroll_to_end();
            self.text_scroll().scroll_to_end();
        } else {
            self.hex_scroll.scroll_to_reveal_item(0);
            self.block_scroll.scroll_to_reveal_item(0);
        }
    }
    pub(super) fn live_anchor(&self) -> Option<(u64, u64)> {
        let (capture, events) = match &self.archive.replay {
            Some(view) => (view.capture, &view.live),
            None => (self.inspector.capture, &self.events),
        };
        events.back().map(|event| (capture, event.seq))
    }
    pub(super) fn return_live(&mut self) {
        self.archive.loading = false;
        if let Some(view) = self.archive.replay.take() {
            self.inspector.capture = view.capture;
            self.inspector.port = view.port;
            self.follow = view.follow;
            self.binary = view.binary;
            self.time_mode = view.time_mode;
            self.idle_ms = view.idle_ms;
            let _ = self.preview_colors(view.highlight);
            self.replace_view(view.live);
        }
    }
    pub(super) fn replay_controls(&self, cx: &Context<Self>) -> Div {
        let Some(view) = &self.archive.replay else {
            return row();
        };
        let mut bar = row()
            .px_3()
            .py(px(6.))
            .gap_2()
            .flex_wrap()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                Self::button(cx, "return-live", "返回实时", true, |s, _, _| {
                    s.return_live()
                })
                .h(px(26.))
                .px(px(10.))
                .text_size(px(12.)),
            )
            .child(muted(format!(
                "只读回放 · {} · {} · 第 {} 页{}",
                self.inspector.port,
                filename(&view.path),
                view.offsets.len(),
                if view.meta.is_some() {
                    " · 含着色快照"
                } else {
                    ""
                }
            )));
        if let Some(meta) = &view.meta {
            for assoc in &meta.associations {
                bar = bar.child(
                    row()
                        .h(px(20.))
                        .px_2()
                        .rounded_full()
                        .bg(rgb(0x243222))
                        .text_size(px(11.))
                        .text_color(rgb(GREEN))
                        .child(format!("已识别 · {}", assoc.title)),
                );
            }
        }
        if self.archive.loading {
            return bar.child(muted("加载中…"));
        }
        if view.offsets.len() > 1 {
            bar = bar.child(
                Self::button(cx, "prev-page", "上一页", false, |s, _, cx| {
                    s.turn_page(false, cx)
                })
                .h(px(26.))
                .px(px(10.))
                .text_size(px(12.)),
            );
        }
        if view.next.is_some() {
            bar = bar.child(
                Self::button(cx, "next-page", "下一页", false, |s, _, cx| {
                    s.turn_page(true, cx)
                })
                .h(px(26.))
                .px(px(10.))
                .text_size(px(12.)),
            );
        }
        bar
    }
    fn turn_page(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(view) = &self.archive.replay else {
            return;
        };
        let mut offsets = view.offsets.clone();
        if forward {
            if let Some(next) = view.next {
                offsets.push(next);
            } else {
                return;
            }
        } else if offsets.len() > 1 {
            offsets.pop();
        } else {
            return;
        }
        self.request_page(view.path.clone(), offsets, cx);
    }
    pub(super) fn history(&self, cx: &Context<Self>) -> Div {
        let files = &self.archive.files;
        let panel = col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_5()
            .gap_3()
            .child(
                row()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("串口历史"),
                    )
                    .child(muted(format!("{} 条", files.len())))
                    .child(div().flex_1())
                    .child(Self::button(
                        cx,
                        "import-history",
                        "导入日志",
                        false,
                        |s, _, cx| s.import_log(cx),
                    ))
                    .child(Self::button(
                        cx,
                        "open-history",
                        "打开目录",
                        false,
                        |s, _, cx| s.open_history_dir(cx),
                    ))
                    .child(Self::button(
                        cx,
                        "refresh-history",
                        "刷新",
                        false,
                        |s, _, cx| s.refresh_history(cx),
                    )),
            )
            .child(muted(if self.archive.loading {
                "正在加载日志…"
            } else if self.archive.scanning {
                "正在读取记录…"
            } else {
                "按最近写入时间排列，点击记录在串口页查看完整收发过程。"
            }));
        if files.is_empty() {
            return panel.when(!self.archive.scanning, |d| {
                d.child(
                    col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child("暂无串口记录")
                        .child(muted("在串口页开启「记录」，自动保存收发数据。")),
                )
            });
        }
        let columns = |name: Div, port: Div, size: Div, action: Div| {
            row()
                .px_3()
                .gap_3()
                .child(name.flex_1().min_w_0().truncate())
                .child(port.w(px(118.)).truncate())
                .child(size.w(px(88.)).text_right())
                .child(action.w(px(58.)).text_right())
        };
        panel
            .child(columns(
                muted("日志文件"),
                muted("端口"),
                muted("大小"),
                muted("操作"),
            ))
            .child(
                div()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(files.iter().enumerate().map(|(i, file)| {
                        let path = file.path.clone();
                        let selected = self.replay_path() == Some(&path);
                        columns(
                            div().font_family("Consolas").child(filename(&path)),
                            div().child(file.port.clone()),
                            muted(file_size(file.size)),
                            div().text_color(rgb(GREEN)).child(if selected {
                                "查看中"
                            } else {
                                "回放 ›"
                            }),
                        )
                        .id(("capture", i))
                        .h(px(42.))
                        .mb_1()
                        .rounded_md()
                        .bg(rgb(if selected { 0x2b4028 } else { PANEL }))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(LINE)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.request_page(path.clone(), vec![0], cx);
                            cx.notify();
                        }))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn legacy_backfill_only_fills_missing_rx_char_time() {
        let mut events = VecDeque::from([
            Event::recorded(1, Duration::from_millis(0), Direction::Rx, b"a"),
            Event::recorded(2, Duration::from_millis(5), Direction::Tx, b"b"),
            Event::recorded(3, Duration::from_millis(10), Direction::Rx, b"c").with_char_us(521),
        ]);
        backfill_char_us(&mut events, 1042);
        assert_eq!(events[0].char_us(), 1042);
        assert_eq!(events[1].char_us(), 0);
        assert_eq!(events[2].char_us(), 521);
    }
}
