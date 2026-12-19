//! Incremental SGR rendering. Only an incomplete escape or UTF-8 suffix is retained.
use crate::highlight::{Span, Style};

const ESC: u8 = 0x1b;
const MAX_ESCAPE: usize = 128;

#[derive(Clone, Default)]
pub struct Decoder {
    style: Style,
    pending: Vec<u8>,
}

impl Decoder {
    /// Decode a fragment without line delimiters. Ranges index the returned string.
    pub fn feed(&mut self, bytes: &[u8], enabled: bool) -> (String, Vec<Span>) {
        if !enabled {
            self.style = Style::default();
        }
        let mut joined;
        let mut input = if self.pending.is_empty() {
            bytes
        } else {
            joined = std::mem::take(&mut self.pending);
            joined.extend_from_slice(bytes);
            joined.as_slice()
        };
        let mut text = String::with_capacity(input.len());
        let mut spans = Vec::new();
        let mut start = 0;
        while let Some(&byte) = input.first() {
            match byte {
                ESC if enabled => match escape(input, self.style) {
                    Escape::Complete(len, style) => {
                        if style != self.style {
                            add_span(&mut spans, start, text.len(), self.style);
                            start = text.len();
                            self.style = style;
                        }
                        input = &input[len..];
                        continue;
                    }
                    Escape::Incomplete => {
                        self.pending.extend_from_slice(input);
                        break;
                    }
                    Escape::Literal => text.push('␛'),
                },
                ESC => text.push('␛'),
                0 => text.push('␀'),
                _ => {
                    let len = input
                        .iter()
                        .position(|&b| b == ESC || b == 0)
                        .unwrap_or(input.len());
                    let (plain, rest) = input.split_at(len);
                    let mut chunks = plain.utf8_chunks().peekable();
                    while let Some(chunk) = chunks.next() {
                        text.push_str(chunk.valid());
                        let invalid = chunk.invalid();
                        if invalid.is_empty() {
                            continue;
                        }
                        // Only a partial character at the very end can be completed later.
                        if rest.is_empty()
                            && chunks.peek().is_none()
                            && std::str::from_utf8(invalid)
                                .unwrap_err()
                                .error_len()
                                .is_none()
                        {
                            self.pending.extend_from_slice(invalid);
                        } else {
                            text.push('�');
                        }
                    }
                    input = rest;
                    continue;
                }
            }
            input = &input[1..];
        }
        add_span(&mut spans, start, text.len(), self.style);
        (text, spans)
    }

    /// Flush incomplete input without resetting the line's final rendition.
    pub fn end_line(&mut self) -> (String, Vec<Span>) {
        let text = match self.pending.as_slice() {
            [] => return (String::new(), Vec::new()),
            [ESC, rest @ ..] => format!("␛{}", String::from_utf8_lossy(rest)),
            _ => String::from("�"),
        };
        self.pending.clear();
        let mut spans = Vec::new();
        add_span(&mut spans, 0, text.len(), self.style);
        (text, spans)
    }
}

fn add_span(spans: &mut Vec<Span>, start: usize, end: usize, style: Style) {
    if start == end || style == Style::default() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.range.end == start
        && last.style == style
    {
        last.range.end = end;
        return;
    }
    spans.push(Span {
        range: start..end,
        style,
    });
}

enum Escape {
    Complete(usize, Style),
    Incomplete,
    Literal,
}

fn escape(input: &[u8], style: Style) -> Escape {
    match input.get(1) {
        None => return Escape::Incomplete,
        Some(b'[') => (),
        _ => return Escape::Literal,
    }
    for (i, &byte) in input.iter().take(MAX_ESCAPE).enumerate().skip(2) {
        match byte {
            b'0'..=b'9' | b';' => (),
            b'm' => {
                let params = std::str::from_utf8(&input[2..i]).unwrap();
                return match sgr(params, style) {
                    Some(next) => Escape::Complete(i + 1, next),
                    None => Escape::Literal,
                };
            }
            _ => return Escape::Literal,
        }
    }
    if input.len() >= MAX_ESCAPE {
        Escape::Literal
    } else {
        Escape::Incomplete
    }
}

// Commit the style only after validating every parameter, including RGB components.
fn sgr(params: &str, mut style: Style) -> Option<Style> {
    let mut args = params.split(';');
    while let Some(arg) = args.next() {
        let code = if arg.is_empty() {
            0
        } else {
            arg.parse::<u8>().ok()?
        };
        match code {
            0 => style = Style::default(),
            1 => style.bold = true,
            22 => style.bold = false,
            30..=37 => style.fg = Some(palette(code - 30)),
            40..=47 => style.bg = Some(palette(code - 40)),
            90..=97 => style.fg = Some(palette(code - 90 + 8)),
            100..=107 => style.bg = Some(palette(code - 100 + 8)),
            39 => style.fg = None,
            49 => style.bg = None,
            38 | 48 => {
                let mut next = || args.next()?.parse::<u8>().ok();
                let color = match next()? {
                    5 => palette(next()?),
                    2 => rgb(next()?, next()?, next()?),
                    _ => return None,
                };
                if code == 38 {
                    style.fg = Some(color);
                } else {
                    style.bg = Some(color);
                }
            }
            _ => return None,
        }
    }
    Some(style)
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

fn palette(index: u8) -> u32 {
    const BASIC: [u32; 16] = [
        0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0xc0c0c0, 0x808080,
        0xff0000, 0x00ff00, 0xffff00, 0x0000ff, 0xff00ff, 0x00ffff, 0xffffff,
    ];
    match index {
        0..=15 => BASIC[index as usize],
        16..=231 => {
            let n = index - 16;
            let level = |v| if v == 0 { 0 } else { 55 + 40 * v };
            rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        _ => {
            let gray = 8 + 10 * (index - 232);
            rgb(gray, gray, gray)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_are_local_utf8_ranges() {
        let mut decoder = Decoder::default();
        let (text, spans) = decoder.feed("a\x1b[1;91;44m中\x1b[22;49mb\x1b[39mc".as_bytes(), true);
        assert_eq!(text, "a中bc");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].range, 1..4);
        assert_eq!(
            spans[0].style,
            Style {
                fg: Some(0xff0000),
                bg: Some(0x000080),
                bold: true
            }
        );
        assert_eq!(spans[1].range, 4..5);
        assert_eq!(
            spans[1].style,
            Style {
                fg: Some(0xff0000),
                ..Style::default()
            }
        );
    }

    #[test]
    fn one_byte_packets_keep_sgr_and_utf8_until_complete() {
        let mut decoder = Decoder::default();
        for byte in "\x1b[38;5;196;48;2;1;2;255m🦀"
            .as_bytes()
            .split_last()
            .unwrap()
            .1
        {
            assert_eq!(decoder.feed(&[*byte], true), (String::new(), vec![]));
        }
        let (text, spans) = decoder.feed(&[0x80], true);
        assert_eq!(text, "🦀");
        assert_eq!(
            spans,
            vec![Span {
                range: 0..4,
                style: Style {
                    fg: Some(0xff0000),
                    bg: Some(0x0102ff),
                    bold: false
                }
            }]
        );
        assert_eq!(palette(232), 0x080808);
        assert_eq!(palette(255), 0xeeeeee);
    }

    #[test]
    fn line_end_flushes_only_pending_bytes() {
        let mut decoder = Decoder::default();
        decoder.feed(b"\x1b[32m\x1b[38;", true);
        let (text, spans) = decoder.end_line();
        assert_eq!(text, "␛[38;");
        assert_eq!(spans[0].range, 0..text.len());
        assert_eq!(decoder.end_line(), (String::new(), vec![]));
        decoder.feed(&[0xe4, 0xb8], true);
        let (text, spans) = decoder.end_line();
        assert_eq!(text, "�");
        assert_eq!(spans[0].style.fg, Some(0x008000));
        assert_eq!(decoder.feed(b"\x1b[mx", true), ("x".into(), vec![]));
    }

    #[test]
    fn invalid_codes_are_literal_and_do_not_partially_apply() {
        let mut decoder = Decoder::default();
        let raw = b"\x1b[1;38;2;256;0;0m\x1b[2J\x1b[999m\0\xff";
        assert_eq!(
            decoder.feed(raw, true),
            ("␛[1;38;2;256;0;0m␛[2J␛[999m␀�".into(), vec![])
        );
        decoder.feed(b"\x1b[1m\x1b[", true);
        assert_eq!(
            decoder.feed(b"0m\x1b[31m\0", false),
            ("␛[0m␛[31m␀".into(), vec![])
        );
        let long = format!("\x1b[{}", "1;".repeat(1024));
        assert_eq!(
            decoder.feed(long.as_bytes(), true).0,
            long.replace('\x1b', "␛")
        );
        assert!(decoder.pending.is_empty());
    }
}
