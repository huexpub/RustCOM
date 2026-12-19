use super::*;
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

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Txt,
    Csv,
    Markdown,
}
impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Csv => "csv",
            Self::Markdown => "md",
        }
    }
}
enum Source {
    Live(VecDeque<Event>),
    History(PathBuf),
}
#[derive(Clone, Copy)]
struct Options {
    format: Format,
    binary: bool,
    time: log_time::TimeMode,
}
impl Options {
    fn write(self, w: &mut impl Write, e: &Event) -> io::Result<()> {
        if self.format == Format::Csv {
            return writeln!(
                w,
                "{},{},{:?},{},{}",
                e.seq,
                e.elapsed.as_micros(),
                e.dir,
                e.bytes.len(),
                hex(&e.bytes)
            );
        }
        let timestamp = log_time::format_time(self.time, e.elapsed, e.timestamp);
        let dir = match e.dir {
            Direction::Rx => "RX",
            Direction::Tx => "TX",
        };
        let text = if self.binary {
            hex(&e.bytes)
        } else {
            let mut result = String::new();
            for c in e.text().chars() {
                if c.is_control() {
                    result.extend(c.escape_default());
                } else {
                    result.push(c);
                }
            }
            result
        };
        if self.format == Format::Markdown {
            let safe = text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('|', "&#124;")
                .replace('`', "&#96;")
                .replace('\\', "&#92;");
            writeln!(
                w,
                "| {timestamp} | {dir} | {} | <code>{safe}</code> |",
                e.bytes.len()
            )
        } else {
            writeln!(w, "{timestamp}  {dir}  {text}")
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
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().unwrap_or(std::path::Path::new(".")))?;
    let mut w = io::BufWriter::new(&mut file);
    match options.format {
        Format::Csv => writeln!(w, "sequence,elapsed_us,direction,length,hex")?,
        Format::Markdown => writeln!(
            w,
            "# RustCOM\n\n| 时间 | 方向 | 字节 | 内容 |\n| --- | --- | ---: | --- |"
        )?,
        Format::Txt => {}
    }
    let truncated = match source {
        Source::Live(events) => {
            for e in events {
                options.write(&mut w, &e)?;
            }
            false
        }
        Source::History(source) => capture::visit(&source, |e| options.write(&mut w, &e))?,
    };
    w.flush()?;
    drop(w);
    file.persist(path).map_err(|e| e.error)?;
    Ok(truncated)
}
impl Desktop {
    pub(super) fn export_choices(&self, cx: &Context<Self>) -> Div {
        let scope = if self.archive.replaying() {
            "整份历史"
        } else {
            "实时缓存"
        };
        let mode = if self.binary { "HEX" } else { "文本" };
        row()
            .flex_wrap()
            .px_3()
            .py_2()
            .bg(rgb(PANEL))
            .child(muted(format!("{scope} · {mode} · CSV 固定为 HEX")))
            .children(
                [
                    (Format::Txt, "TXT"),
                    (Format::Csv, "CSV"),
                    (Format::Markdown, "Markdown"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (format, label))| {
                    Self::button(cx, ("save-format", i), label, false, move |s, _, cx| {
                        s.save_as(format, cx)
                    })
                }),
            )
            .child(Self::button(
                cx,
                "dismiss-export",
                "取消",
                false,
                |s, _, _| s.export_menu = false,
            ))
    }
    fn save_as(&mut self, format: Format, cx: &mut Context<Self>) {
        self.export_menu = false;
        if self.events.is_empty() {
            self.message = "当前没有可导出的数据".into();
            return;
        }
        let options = Options {
            format,
            binary: self.binary,
            time: self.time_mode,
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
    #[core::prelude::v1::test]
    fn exports_both_directions_and_escapes_data() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let events = VecDeque::from([
            Event::recorded(0, Duration::ZERO, Direction::Tx, b"AT\r\n"),
            Event::recorded(1, Duration::from_millis(5), Direction::Rx, "中|<b>\n"),
        ]);
        for format in [Format::Txt, Format::Csv, Format::Markdown] {
            let options = Options {
                format,
                binary: false,
                time: log_time::TimeMode::Elapsed,
            };
            let path = dir.path().join(format!("out.{}", format.extension()));
            assert!(!export(
                path.clone(),
                Source::Live(events.clone()),
                options
            )?);
            let data = std::fs::read_to_string(&path)?;
            match format {
                Format::Txt => assert_eq!(
                    data,
                    "000000.000  TX  AT\\r\\n\n000000.005  RX  中|<b>\\n\n"
                ),
                Format::Csv => assert!(data.contains("0,0,Tx,4,41 54 0D 0A\n1,5000,Rx,")),
                Format::Markdown => assert!(data.contains("中&#124;&lt;b&gt;")),
            }
            assert!(
                export(
                    path.clone(),
                    Source::History(dir.path().join("missing.log")),
                    options
                )
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(path)?, data);
        }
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
                time: log_time::TimeMode::Elapsed
            }
        )?);
        let text = std::fs::read_to_string(dest)?;
        assert_eq!(text.lines().count(), uart::LIMIT + 1);
        assert!(text.ends_with("TX  00 01\n"));
        Ok(())
    }
}
