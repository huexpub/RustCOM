use super::*;
use rustcom_analysis::ansi;

pub(super) fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(data.len() * 3);
    for b in data {
        if !s.is_empty() {
            s.push(' ')
        }
        write!(s, "{b:02X}").unwrap()
    }
    s
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    RcomLog,
    Txt,
    Markdown,
    Csv,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::RcomLog => capture::RCOMLOG_EXT,
            Self::Txt => "txt",
            Self::Markdown => "md",
            Self::Csv => "csv",
        }
    }
}

enum Source {
    Live(VecDeque<Event>),
    History(PathBuf),
}

struct Options {
    format: Format,
    binary: bool,
    ansi: bool,
    time: log_time::TimeMode,
    port: String,
    meta: capture::Meta,
}

struct ContentWriter {
    decoders: [ansi::Decoder; 2],
    ansi: bool,
    binary: bool,
}

impl ContentWriter {
    fn new(binary: bool, ansi: bool) -> Self {
        Self {
            decoders: [ansi::Decoder::default(), ansi::Decoder::default()],
            ansi,
            binary,
        }
    }

    fn format_event(&mut self, e: &Event) -> String {
        if self.binary {
            return hex(&e.bytes);
        }
        let decoder = &mut self.decoders[e.dir as usize];
        // Use ANSI decoder when enabled so escape color codes are stripped cleanly
        // into the exact plain text visible in the terminal window.
        let (text, _) = decoder.feed(&e.bytes, self.ansi);
        text
    }

    fn finish_remaining(&mut self) -> String {
        if self.binary {
            return String::new();
        }
        let mut rest = String::new();
        for decoder in &mut self.decoders {
            let (tail, _) = decoder.end_line();
            if !tail.is_empty() {
                rest.push_str(&tail);
            }
        }
        rest
    }
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\r', '\n']) {
        let escaped = value.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        value.to_owned()
    }
}

fn max_backtick_run(text: &str) -> usize {
    let mut best = 0usize;
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

fn write_event(
    w: &mut impl Write,
    options: &Options,
    content: &mut ContentWriter,
    e: &Event,
) -> io::Result<()> {
    match options.format {
        Format::RcomLog => capture::write_record(w, e),
        Format::Txt => {
            let text = content.format_event(e);
            if options.binary {
                writeln!(w, "{text}")
            } else {
                w.write_all(text.as_bytes())
            }
        }
        Format::Markdown => {
            let text = content.format_event(e);
            if options.binary {
                writeln!(w, "{text}")
            } else {
                w.write_all(text.as_bytes())
            }
        }
        Format::Csv => {
            let timestamp = log_time::format_time(options.time, e.elapsed, e.timestamp);
            let dir = match e.dir {
                Direction::Rx => "RX",
                Direction::Tx => "TX",
            };
            let text = content.format_event(e);
            writeln!(
                w,
                "{},{},{},{},{}",
                e.seq,
                timestamp,
                dir,
                e.bytes.len(),
                csv_cell(&text)
            )
        }
    }
}

fn export(path: PathBuf, source: Source, options: Options) -> io::Result<bool> {
    if !path
        .extension()
        .and_then(|v| v.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(options.format.extension()))
    {
        return Err(io::Error::other(format!(
            "请使用 .{} 扩展名",
            options.format.extension()
        )));
    }
    let parent = path.parent().unwrap_or(std::path::Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    let mut w = io::BufWriter::new(&mut file);
    let mut content = ContentWriter::new(options.binary, options.ansi);
    let truncated = if options.format == Format::Markdown {
        // Stream body to a temp file first so we pick a safe backtick fence
        // without loading huge history captures into memory.
        let mut body_file = tempfile::tempfile()?;
        let mut max_ticks = 0usize;
        let mut ended_with_nl = true;
        let mut write_md = |e: &Event| -> io::Result<()> {
            let text = content.format_event(e);
            max_ticks = max_ticks.max(max_backtick_run(&text));
            if options.binary {
                writeln!(body_file, "{text}")?;
                ended_with_nl = true;
            } else if !text.is_empty() {
                body_file.write_all(text.as_bytes())?;
                ended_with_nl = text.ends_with('\n');
            }
            Ok(())
        };
        let truncated = match source {
            Source::Live(events) => {
                for e in events {
                    write_md(&e)?;
                }
                false
            }
            Source::History(source) => capture::visit(&source, |e| write_md(&e))?,
        };
        let tail = content.finish_remaining();
        if !tail.is_empty() {
            max_ticks = max_ticks.max(max_backtick_run(&tail));
            body_file.write_all(tail.as_bytes())?;
            ended_with_nl = tail.ends_with('\n');
        }
        let fence = "`".repeat((max_ticks + 1).max(3));
        let mode = if options.binary { "HEX" } else { "文本" };
        let lang = if options.binary { "" } else { "text" };
        writeln!(
            w,
            "# RustCOM 串口内容\n\n- 端口: {}\n- 视图: {mode}\n\n{fence}{lang}",
            options.port
        )?;
        use std::io::{Seek, SeekFrom};
        body_file.seek(SeekFrom::Start(0))?;
        io::copy(&mut body_file, &mut w)?;
        if !ended_with_nl {
            writeln!(w)?;
        }
        writeln!(w, "{fence}")?;
        truncated
    } else {
        match options.format {
            Format::RcomLog => capture::write_header(&mut w, &options.port, &options.meta)?,
            Format::Csv => {
                // UTF-8 BOM lets Excel open Chinese content without garbling.
                w.write_all(b"\xEF\xBB\xBF")?;
                writeln!(w, "序号,时间,方向,字节数,内容")?;
            }
            Format::Txt => {}
            Format::Markdown => unreachable!(),
        }
        let truncated = match source {
            Source::Live(events) => {
                for e in events {
                    write_event(&mut w, &options, &mut content, &e)?;
                }
                false
            }
            Source::History(source) => {
                capture::visit(&source, |e| write_event(&mut w, &options, &mut content, &e))?
            }
        };
        if options.format == Format::Txt {
            let tail = content.finish_remaining();
            if !tail.is_empty() {
                w.write_all(tail.as_bytes())?;
            }
        }
        truncated
    };
    w.flush()?;
    drop(w);
    file.persist(path).map_err(|e| e.error)?;
    Ok(truncated)
}

const MAX_CLIPBOARD_BYTES: usize = 32 * 1024 * 1024;

fn export_plain_text(source: Source, binary: bool, ansi: bool) -> io::Result<(String, bool)> {
    let mut out = Vec::new();
    let mut content = ContentWriter::new(binary, ansi);
    let mut push = |e: &Event| -> io::Result<()> {
        let text = content.format_event(e);
        if out.len() + text.len() + 1 > MAX_CLIPBOARD_BYTES {
            return Err(io::Error::other("内容超过 32 MiB，请改用 TXT 文件导出"));
        }
        if binary {
            out.extend_from_slice(text.as_bytes());
            out.push(b'\n');
        } else {
            out.extend_from_slice(text.as_bytes());
        }
        Ok(())
    };
    let truncated = match source {
        Source::Live(events) => {
            for e in events {
                push(&e)?;
            }
            false
        }
        Source::History(path) => capture::visit(&path, |e| push(&e))?,
    };
    let tail = content.finish_remaining();
    if !tail.is_empty() {
        if out.len() + tail.len() > MAX_CLIPBOARD_BYTES {
            return Err(io::Error::other("内容超过 32 MiB，请改用 TXT 文件导出"));
        }
        out.extend_from_slice(tail.as_bytes());
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    Ok((text, truncated))
}

impl Desktop {
    fn export_option_card(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        icon_name: &'static str,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        accent: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        row()
            .id(id)
            .w_full()
            .items_center()
            .gap_3()
            .px_3()
            .py(px(10.))
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(rgb(if accent { 0x3f6438 } else { LINE }))
            .bg(rgb(if accent { 0x1b2619 } else { BG }))
            .hover(|d| {
                d.bg(rgb(if accent { 0x243222 } else { 0x222832 }))
                    .border_color(rgb(if accent { GREEN } else { BLUE }))
            })
            .child(
                div()
                    .size(px(32.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(rgb(if accent { 0x2b4028 } else { PANEL }))
                    .child(
                        icon(icon_name)
                            .size(px(16.))
                            .text_color(rgb(if accent { GREEN } else { BLUE })),
                    ),
            )
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(if accent { GREEN } else { TEXT }))
                            .child(title.into()),
                    )
                    .child(muted(subtitle.into()).text_size(px(11.)).whitespace_normal()),
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                action(s, w, cx);
                cx.notify();
            }))
    }

    fn export_compact_card(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        icon_name: &'static str,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        col()
            .id(id)
            .flex_1()
            .min_w_0()
            .gap_1()
            .p(px(10.))
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(BG))
            .hover(|d| d.bg(rgb(0x222832)).border_color(rgb(BLUE)))
            .child(
                row()
                    .gap(px(6.))
                    .child(icon(icon_name).size(px(15.)).text_color(rgb(BLUE)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .child(title.into()),
                    ),
            )
            .child(muted(subtitle.into()).text_size(px(11.)).whitespace_normal())
            .on_click(cx.listener(move |s, _, w, cx| {
                action(s, w, cx);
                cx.notify();
            }))
    }

    pub(super) fn export_dialog(&self, cx: &Context<Self>) -> Div {
        let scope = if self.archive.replaying() {
            "整份历史"
        } else {
            "实时缓存"
        };
        let mode = if self.binary { "HEX" } else { "文本" };
        let card = col()
            .relative()
            .w_full()
            .max_w(px(540.))
            .p_4()
            .gap_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_lg()
            .child(
                row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("导出与导入"),
                    )
                    .child(
                        row()
                            .h(px(20.))
                            .px_2()
                            .rounded_full()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .text_size(px(11.))
                            .text_color(rgb(DIM))
                            .child(format!("{scope} · {mode}")),
                    )
                    .child(div().flex_1())
                    .child(
                        row()
                            .id("close-export-dialog")
                            .size(px(24.))
                            .rounded_md()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(rgb(DIM))
                            .hover(|d| d.bg(rgb(0x222832)).text_color(rgb(TEXT)))
                            .child(icon("x").size(px(14.)).text_color(rgb(DIM)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.export_menu = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                col()
                    .gap(px(6.))
                    .child(muted("程序格式（可导入回放）").text_size(px(11.)))
                    .child(Self::export_option_card(
                        cx,
                        "save-rcomlog",
                        "file-cog",
                        "导出 RustCOM 日志（.rcomlog）",
                        "保存原始收发数据、高亮着色规则、时间格式及已识别插件快照",
                        true,
                        |s, _, cx| s.save_as(Format::RcomLog, cx),
                    ))
                    .child(Self::export_option_card(
                        cx,
                        "import-rcomlog",
                        "upload",
                        "导入日志文件（.rcomlog / .log）",
                        "打开已保存的文件进行只读回放，不覆盖当前高亮配置",
                        false,
                        |s, _, cx| {
                            s.export_menu = false;
                            s.import_log(cx);
                        },
                    )),
            )
            .child(div().w_full().h(px(1.)).bg(rgb(LINE)))
            .child(
                col()
                    .gap(px(6.))
                    .child(muted(format!("窗口纯内容（{mode}，无着色转义）")).text_size(px(11.)))
                    .child(
                        row()
                            .items_stretch()
                            .gap_2()
                            .child(Self::export_compact_card(
                                cx,
                                "copy-txt",
                                "copy",
                                "剪贴板",
                                "复制纯文本或 HEX",
                                |s, _, cx| s.copy_plain_to_clipboard(cx),
                            ))
                            .child(Self::export_compact_card(
                                cx,
                                "save-txt",
                                "file-text",
                                "TXT",
                                "纯显示文本或 HEX",
                                |s, _, cx| s.save_as(Format::Txt, cx),
                            ))
                            .child(Self::export_compact_card(
                                cx,
                                "save-md",
                                "book-open-text",
                                "Markdown",
                                "自适应代码块纯内容",
                                |s, _, cx| s.save_as(Format::Markdown, cx),
                            ))
                            .child(Self::export_compact_card(
                                cx,
                                "save-csv",
                                "file-spreadsheet",
                                "Excel",
                                "UTF-8 BOM .csv 表格",
                                |s, _, cx| s.save_as(Format::Csv, cx),
                            )),
                    ),
            )
            .child(
                row()
                    .items_center()
                    .pt_1()
                    .child(muted("不受搜索过滤影响").text_size(px(11.)))
                    .child(div().flex_1())
                    .child(
                        Self::button(cx, "dismiss-export", "取消", false, |s, _, _| {
                            s.export_menu = false
                        })
                        .h(px(28.))
                        .px_4()
                        .text_size(px(12.)),
                    ),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .occlude()
            .child(
                div()
                    .id("export-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(rgba(0x000000aa))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.export_menu = false;
                        cx.notify();
                    })),
            )
            .child(card)
    }

    fn copy_plain_to_clipboard(&mut self, cx: &mut Context<Self>) {
        self.export_menu = false;
        if self.events.is_empty() {
            self.message = "当前没有可复制的数据".into();
            return;
        }
        let binary = self.binary;
        let ansi = self.colors.settings.ansi;
        let source = self.replay_path().map_or_else(
            || Source::Live(self.events.clone()),
            |path| Source::History(path.clone()),
        );
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { export_plain_text(source, binary, ansi) })
                .await;
            let _ = weak.update(cx, |s, cx| {
                match result {
                    Ok((text, truncated)) => {
                        let bytes = text.len();
                        let lines = text.lines().count();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        s.message = if truncated {
                            format!("已复制 {lines} 行（{bytes} B）到剪贴板，已跳过未写完的末条记录")
                        } else {
                            format!("已复制 {lines} 行（{bytes} B）到剪贴板")
                        };
                    }
                    Err(e) => s.message = format!("复制失败 · {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_as(&mut self, format: Format, cx: &mut Context<Self>) {
        self.export_menu = false;
        if self.events.is_empty() {
            self.message = "当前没有可导出的数据".into();
            return;
        }
        let port = if self.inspector.port.is_empty() {
            self.config.port.clone()
        } else {
            self.inspector.port.clone()
        };
        let meta = capture::Meta {
            binary: self.binary,
            time_mode: self.time_mode,
            idle_ms: self.idle_ms,
            highlight: self.colors.settings.clone(),
            associations: self.device.associations.clone(),
        };
        let options = Options {
            format,
            binary: self.binary,
            ansi: self.colors.settings.ansi,
            time: self.time_mode,
            port,
            meta,
        };
        let source = self.replay_path().map_or_else(
            || Source::Live(self.events.clone()),
            |path| Source::History(path.clone()),
        );
        let name = self
            .replay_path()
            .and_then(|p| p.file_stem()?.to_str())
            .unwrap_or("rustcom");
        let filename = format!("{name}.{}", format.extension());
        let directory = preferences::root().unwrap_or_default();
        let dialog = cx.prompt_for_new_path(&directory, Some(&filename));
        cx.spawn(async move |weak, cx| {
            let msg = match dialog.await {
                Ok(Ok(Some(path))) => {
                    let label = path.display().to_string();
                    match cx
                        .background_executor()
                        .spawn(async move { export(path, source, options) })
                        .await
                    {
                        Ok(false) => format!("已保存 {label}"),
                        Ok(true) => format!("已保存 {label}，已跳过未写完的末条记录"),
                        Err(e) => format!("导出失败 · {e}"),
                    }
                }
                Ok(Ok(None)) => return,
                _ => "打开保存窗口失败".into(),
            };
            let _ = weak.update(cx, |s, cx| {
                s.message = msg;
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_meta() -> capture::Meta {
        let mut highlight = rustcom_analysis::highlight::Settings::default();
        highlight.rules.push(rustcom_analysis::highlight::Rule {
            name: "告警".into(),
            pattern: "ERR".into(),
            enabled: true,
            regex: false,
            ignore_case: false,
            whole_line: false,
            direction: Some(true),
            fg: Some(0xff4444),
            bg: None,
            bold: true,
        });
        capture::Meta {
            binary: false,
            time_mode: log_time::TimeMode::Elapsed,
            idle_ms: 20,
            highlight,
            associations: vec![device::Association {
                plugin: "test.plugin".into(),
                title: "示例设备".into(),
                evidence: "RX FE A5".into(),
            }],
        }
    }

    #[core::prelude::v1::test]
    fn exports_plain_content_and_rcomlog_snapshot() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let events = VecDeque::from([
            Event::recorded(0, Duration::ZERO, Direction::Tx, b"AT\r\n"),
            Event::recorded(
                1,
                Duration::from_millis(5),
                Direction::Rx,
                "\x1b[32mOK\x1b[0m|<b>`x`\n",
            ),
        ]);
        let meta = sample_meta();
        for format in [Format::RcomLog, Format::Txt, Format::Markdown, Format::Csv] {
            let options = Options {
                format,
                binary: false,
                ansi: true,
                time: log_time::TimeMode::Elapsed,
                port: "COM9".into(),
                meta: meta.clone(),
            };
            let path = dir.path().join(format!("out.{}", format.extension()));
            assert!(!export(
                path.clone(),
                Source::Live(events.clone()),
                options
            )?);
            let data = std::fs::read_to_string(&path)?;
            match format {
                Format::RcomLog => {
                    let loaded = capture::load(&path, 0)?;
                    assert_eq!(loaded.port, "COM9");
                    assert_eq!(loaded.events.len(), 2);
                    let loaded_meta = loaded.meta.expect("rcomlog meta");
                    assert_eq!(loaded_meta, meta);
                }
                Format::Txt => {
                    assert_eq!(data, "AT\r\nOK|<b>`x`\n");
                    assert!(!data.contains("\x1b["));
                }
                Format::Markdown => {
                    assert!(data.contains("```text\nAT\r\nOK|<b>`x`\n```\n"));
                    assert!(!data.contains("<code>"));
                    assert!(!data.contains("&lt;"));
                    assert!(!data.contains("&#124;"));
                }
                Format::Csv => {
                    assert!(data.starts_with('\u{FEFF}'));
                    assert!(data.contains("序号,时间,方向,字节数,内容\n"));
                    assert!(data.contains("0,000000.000,TX,4,\"AT\r\n\"\n"));
                    assert!(data.contains("1,000000.005,RX,"));
                    assert!(!data.contains("\x1b["));
                }
            }
            let bad_options = Options {
                format,
                binary: false,
                ansi: true,
                time: log_time::TimeMode::Elapsed,
                port: "COM9".into(),
                meta: meta.clone(),
            };
            assert!(
                export(
                    path.clone(),
                    Source::History(dir.path().join("missing.log")),
                    bad_options
                )
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(path)?, data);
        }
        Ok(())
    }

    #[core::prelude::v1::test]
    fn markdown_fence_expands_for_backticks() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let events = VecDeque::from([Event::recorded(0, Duration::ZERO, Direction::Rx, "```hi```")]);
        let path = dir.path().join("fence.md");
        export(
            path.clone(),
            Source::Live(events),
            Options {
                format: Format::Markdown,
                binary: false,
                ansi: true,
                time: log_time::TimeMode::Elapsed,
                port: "COM1".into(),
                meta: capture::Meta::default(),
            },
        )?;
        let data = std::fs::read_to_string(path)?;
        assert!(data.contains("````text\n```hi```\n````\n"));
        Ok(())
    }

    #[core::prelude::v1::test]
    fn exports_entire_history_beyond_one_page() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut writer = capture::Writer::create(dir.path(), "COM9")?;
        writer.append(
            (0..uart::LIMIT)
                .map(|i| Event::recorded(i as u64, Duration::ZERO, Direction::Rx, [255]))
                .collect(),
        )?;
        writer.append(vec![Event::recorded(
            uart::LIMIT as u64,
            Duration::ZERO,
            Direction::Tx,
            [0, 1],
        )])?;
        writer.finish()?;
        let path = std::fs::read_dir(dir.path())?.next().unwrap()?.path();
        assert_eq!(capture::port(&path)?, "COM9");
        let dest = dir.path().join("out.txt");
        assert!(!export(
            dest.clone(),
            Source::History(path),
            Options {
                format: Format::Txt,
                binary: true,
                ansi: true,
                time: log_time::TimeMode::Elapsed,
                port: "COM9".into(),
                meta: capture::Meta::default(),
            }
        )?);
        let text = std::fs::read_to_string(dest)?;
        assert_eq!(text.lines().count(), uart::LIMIT + 1);
        assert!(text.ends_with("00 01\n"));
        Ok(())
    }
}
