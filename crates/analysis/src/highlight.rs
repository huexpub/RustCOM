//! Highlight visible UTF-8 text, independent of transport framing and rendering.
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, ops::Range};

pub const MAX_RULES: usize = 32;
pub const MAX_PATTERN_BYTES: usize = 512;
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_MATCHES: usize = 128;
const MAX_ANSI: usize = 512;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub ansi: bool,
    pub levels: bool,
    pub esp: bool,
    pub rules: Vec<Rule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ansi: true,
            levels: true,
            esp: true,
            rules: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub pattern: String,
    pub enabled: bool,
    pub regex: bool,
    pub ignore_case: bool,
    pub whole_line: bool,
    /// None for either direction, true for RX, false for TX.
    pub direction: Option<bool>,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            name: String::new(),
            pattern: String::new(),
            enabled: true,
            regex: false,
            ignore_case: false,
            whole_line: false,
            direction: None,
            fg: None,
            bg: None,
            bold: false,
        }
    }
}

/// Colors are 0xRRGGBB. Missing colors and false bold inherit lower layers.
#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub style: Style,
}

#[derive(Clone, Debug)]
struct CompiledRule {
    matcher: Regex,
    whole_line: bool,
    direction: Option<bool>,
    style: Style,
}

#[derive(Clone, Debug)]
pub struct Engine {
    ansi: bool,
    levels: Option<Regex>,
    esp: Option<Regex>,
    rules: Vec<CompiledRule>,
    pub(crate) search: Option<Search>,
}

#[derive(Clone, Debug)]
pub struct Search {
    matcher: Regex,
    direction: Option<bool>,
}
impl Search {
    pub fn compile(
        pattern: &str,
        regex: bool,
        ignore_case: bool,
        direction: Option<bool>,
    ) -> Result<Self, String> {
        if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES {
            return Err(format!("搜索内容需要 1–{MAX_PATTERN_BYTES} 字节"));
        }
        let pattern = if regex {
            pattern.to_owned()
        } else {
            regex::escape(pattern)
        };
        let matcher = compile_pattern(&pattern, ignore_case)
            .map_err(|e| format!("无效或过于复杂的搜索表达式：{e}"))?;
        Ok(Self { matcher, direction })
    }
    pub(crate) fn ranges(&self, text: &str, rx: bool) -> (Vec<Range<usize>>, bool) {
        if self.direction.is_some_and(|d| d != rx) {
            return Default::default();
        }
        if text.len() > MAX_LINE_BYTES {
            return (Vec::new(), true);
        }
        let mut matches = self.matcher.find_iter(text);
        let hits = matches
            .by_ref()
            .take(MAX_MATCHES)
            .filter(|m| !m.is_empty())
            .map(|m| m.range())
            .collect();
        (hits, matches.next().is_some())
    }
}
fn compile_pattern(pattern: &str, ignore_case: bool) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(ignore_case)
        .nest_limit(32)
        .size_limit(256 * 1024)
        .dfa_size_limit(256 * 1024)
        .build()
}
impl Engine {
    pub fn set_search(&mut self, search: Option<Search>) {
        self.search = search;
    }

    pub fn compile(settings: &Settings) -> Result<Self, String> {
        if settings.rules.len() > MAX_RULES {
            return Err(format!("高亮规则最多 {MAX_RULES} 条"));
        }
        let mut rules = Vec::new();
        for (index, rule) in settings.rules.iter().enumerate() {
            let number = index + 1;
            if rule.pattern.len() > MAX_PATTERN_BYTES {
                return Err(format!(
                    "第 {number} 条高亮规则超过 {MAX_PATTERN_BYTES} 字节"
                ));
            }
            if !rule.enabled {
                continue;
            }
            if rule.pattern.is_empty() {
                return Err(format!("第 {number} 条高亮规则的匹配内容不能为空"));
            }
            let pattern = if rule.regex {
                rule.pattern.clone()
            } else {
                regex::escape(&rule.pattern)
            };
            let matcher = compile_pattern(&pattern, rule.ignore_case)
                .map_err(|e| format!("第 {number} 条高亮规则无效或过于复杂：{e}"))?;
            rules.push(CompiledRule {
                matcher,
                whole_line: rule.whole_line,
                direction: rule.direction,
                style: Style {
                    fg: rule.fg,
                    bg: rule.bg,
                    bold: rule.bold,
                },
            });
        }
        Ok(Self {
            search: None,
            ansi: settings.ansi,
            levels: settings.levels.then(|| {
                Regex::new(
                    r"(?i-u)\b(?:fatal|panic|error|err|warn|warning|info|debug|trace|verbose)\b",
                )
                .unwrap()
            }),
            esp: settings.esp.then(|| {
                Regex::new(r"^[ \t]*([EWIDV])[ \t]+(\([0-9]+\))[ \t]+([^:\s]+):").unwrap()
            }),
            rules,
        })
    }

    /// Return sorted disjoint runs. Skip matching oversized lines entirely to
    /// avoid inventing a line ending for anchored patterns at a truncation point.
    pub fn apply(&self, line: &str, rx: bool, ansi: &[Span]) -> Vec<Span> {
        let mut spans = Vec::new();
        if self.ansi {
            spans.extend(
                ansi.iter()
                    .take(MAX_ANSI)
                    .filter(|s| {
                        !s.range.is_empty()
                            && line.get(s.range.clone()).is_some()
                            && s.style != Style::default()
                    })
                    .cloned(),
            );
        }
        if line.len() > MAX_LINE_BYTES || line.is_empty() {
            return merge(spans);
        }
        if let Some(levels) = &self.levels {
            for m in levels.find_iter(line).take(MAX_MATCHES) {
                spans.push(Span {
                    range: m.range(),
                    style: level_style(m.as_str()),
                });
            }
        }
        if let Some(c) = self.esp.as_ref().and_then(|re| re.captures(line)) {
            let level = &c[1];
            for (index, style) in [
                level_style(level),
                Style {
                    fg: Some(0x8492a6),
                    ..Style::default()
                },
                Style {
                    fg: Some(0x38bdf8),
                    bold: true,
                    ..Style::default()
                },
            ]
            .into_iter()
            .enumerate()
            {
                spans.push(Span {
                    range: c.get(index + 1).unwrap().range(),
                    style,
                });
            }
        }
        for rule in &self.rules {
            if rule.direction.is_some_and(|dir| dir != rx) || rule.style == Style::default() {
                continue;
            }
            // Count empty matches against the budget, even in whole-line mode.
            for m in rule.matcher.find_iter(line).take(MAX_MATCHES) {
                if m.is_empty() {
                    continue;
                }
                let range = if rule.whole_line {
                    0..line.len()
                } else {
                    m.range()
                };
                spans.push(Span {
                    range,
                    style: rule.style,
                });
                if rule.whole_line {
                    break;
                }
            }
        }
        merge(spans)
    }
}

fn level_style(level: &str) -> Style {
    let (fg, bold) = match level.as_bytes()[0].to_ascii_uppercase() {
        b'E' | b'F' | b'P' => (0xef4444, true),
        b'W' => (0xf59e0b, true),
        b'I' => (0x22c55e, false),
        b'D' => (0x818cf8, false),
        _ => (0x94a3b8, false),
    };
    Style {
        fg: Some(fg),
        bg: None,
        bold,
    }
}

// Input order is priority. Sweep endpoints with separate active sets so
// removing a foreground restores the previous foreground even under a background.
pub(crate) fn merge(spans: Vec<Span>) -> Vec<Span> {
    if spans.len() < 2 {
        return spans;
    }
    let mut edges = Vec::with_capacity(2 * spans.len());
    for (i, span) in spans.iter().enumerate() {
        edges.push((span.range.start, i, true));
        edges.push((span.range.end, i, false));
    }
    edges.sort_unstable();
    let mut fg = BTreeSet::new();
    let mut bg = BTreeSet::new();
    let mut bold = 0usize;
    let mut start = 0;
    let mut result: Vec<Span> = Vec::new();
    for (end, i, entering) in edges {
        if start < end {
            let style = Style {
                fg: fg.last().map(|&(_, color)| color),
                bg: bg.last().map(|&(_, color)| color),
                bold: bold > 0,
            };
            if style != Style::default() {
                if let Some(prev) = result
                    .last_mut()
                    .filter(|p| p.range.end == start && p.style == style)
                {
                    prev.range.end = end;
                } else {
                    result.push(Span {
                        range: start..end,
                        style,
                    });
                }
            }
            start = end;
        }
        let style = spans[i].style;
        for (set, color) in [(&mut fg, style.fg), (&mut bg, style.bg)] {
            if let Some(color) = color {
                if entering {
                    set.insert((i, color));
                } else {
                    set.remove(&(i, color));
                }
            }
        }
        if style.bold {
            if entering {
                bold += 1;
            } else {
                bold -= 1;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str) -> Rule {
        Rule {
            pattern: pattern.into(),
            fg: Some(7),
            ..Rule::default()
        }
    }

    fn engine(rules: Vec<Rule>) -> Engine {
        Engine::compile(&Settings {
            rules,
            ..Settings::default()
        })
        .unwrap()
    }

    fn span(range: Range<usize>, fg: Option<u32>, bg: Option<u32>, bold: bool) -> Span {
        Span {
            range,
            style: Style { fg, bg, bold },
        }
    }

    #[test]
    fn levels_use_word_boundaries_and_esp_requires_a_prefix() {
        let e = engine(vec![]);
        let line = " [Warn] ERROR_COUNT terror DEBUG 信息INFO中文";
        let runs = e.apply(line, true, &[]);
        let tokens: Vec<_> = runs.iter().map(|s| &line[s.range.clone()]).collect();
        assert_eq!(tokens, ["Warn", "DEBUG", "INFO"]);
        assert!(runs[0].style.bold);
        assert!(e.apply("msg: E (12) wifi: 超时", true, &[]).is_empty());
        for level in ["E", "W", "I", "D", "V"] {
            let line = format!("{level} (123) 模块: 日志");
            let runs = e.apply(&line, true, &[]);
            assert_eq!(runs.len(), 3);
            assert_eq!(runs[0].style, level_style(level));
            assert_eq!(&line[runs[1].range.clone()], "(123)");
            assert_eq!(&line[runs[2].range.clone()], "模块");
        }
    }

    #[test]
    fn independent_toggles_and_malformed_ansi_offsets() {
        let line = "E (12) wifi: ERROR中";
        let ansi = [
            span(0..1, Some(1), None, false),
            span(19..20, Some(2), None, false),
            span(0..99, None, None, true),
            span(1..1, None, None, true),
        ];
        let mut settings = Settings {
            levels: false,
            esp: false,
            ..Settings::default()
        };
        assert_eq!(
            Engine::compile(&settings).unwrap().apply(line, true, &ansi),
            ansi[..1]
        );
        settings.ansi = false;
        settings.levels = true;
        let runs = Engine::compile(&settings).unwrap().apply(line, true, &ansi);
        assert_eq!(
            runs,
            [Span {
                range: 13..18,
                style: level_style("ERROR")
            }]
        );
        settings.esp = true;
        settings.levels = false;
        assert_eq!(
            Engine::compile(&settings)
                .unwrap()
                .apply(line, true, &ansi)
                .len(),
            3
        );
    }

    #[test]
    fn literal_case_and_direction_and_whole_line_regex() {
        let e = engine(vec![
            Rule {
                direction: Some(true),
                ignore_case: true,
                ..rule("a.+")
            },
            Rule {
                direction: Some(false),
                regex: true,
                whole_line: true,
                ..rule(r"中[0-9]+")
            },
        ]);
        let line = "中9A.+🙂a.+";
        assert_eq!(
            e.apply(line, true, &[]),
            [
                span(4..7, Some(7), None, false),
                span(11..14, Some(7), None, false)
            ]
        );
        assert_eq!(
            e.apply(line, false, &[]),
            [span(0..14, Some(7), None, false)]
        );
        assert!(e.apply("中文aX", false, &[]).is_empty());
        assert!(engine(vec![rule("A")]).apply("a", true, &[]).is_empty());
    }

    #[test]
    fn later_rules_override_only_set_attributes_and_restore_lower_layers() {
        let e = engine(vec![
            rule("RRO"),
            Rule {
                fg: Some(8),
                ..rule("RO")
            },
            Rule {
                fg: None,
                bg: Some(9),
                ..rule("OR!")
            },
        ]);
        let runs = e.apply("ERROR!", true, &[span(0..6, Some(1), Some(2), false)]);
        let red = level_style("ERROR").fg;
        assert_eq!(
            runs,
            [
                span(0..1, red, Some(2), true),
                span(1..2, Some(7), Some(2), true),
                span(2..3, Some(8), Some(2), true),
                span(3..4, Some(8), Some(9), true),
                span(4..5, red, Some(9), true),
                span(5..6, Some(1), Some(9), false),
            ]
        );
    }

    #[test]
    fn empty_matches_never_trigger_even_for_whole_line_rules() {
        let e = engine(vec![Rule {
            regex: true,
            whole_line: true,
            ..rule("x*")
        }]);
        for text in ["", "中文", "abc"] {
            assert!(e.apply(text, true, &[]).is_empty());
        }
        assert_eq!(
            e.apply("中x", true, &[]),
            [span(0..4, Some(7), None, false)]
        );
    }

    #[test]
    fn compilation_bounds_and_disabled_invalid_rules() {
        for rules in [
            vec![rule("")],
            vec![rule(&"a".repeat(MAX_PATTERN_BYTES + 1))],
            vec![rule("a"); MAX_RULES + 1],
            vec![Rule {
                regex: true,
                ..rule("a{1000000}")
            }],
        ] {
            assert!(
                Engine::compile(&Settings {
                    rules,
                    ..Settings::default()
                })
                .is_err()
            );
        }
        let invalid = Rule {
            regex: true,
            ..rule("[")
        };
        let error = Engine::compile(&Settings {
            rules: vec![rule("a"), invalid.clone()],
            ..Settings::default()
        })
        .unwrap_err();
        assert!(error.contains("第 2 条"));
        assert!(
            engine(vec![Rule {
                enabled: false,
                ..invalid
            }])
            .apply("[", true, &[])
            .is_empty()
        );
        engine(vec![rule("a"); MAX_RULES]);
    }

    #[test]
    fn matching_is_bounded_and_identical_adjacent_runs_coalesce() {
        let e = engine(vec![rule("a")]);
        assert_eq!(
            e.apply("aa a", true, &[]),
            [
                span(0..2, Some(7), None, false),
                span(3..4, Some(7), None, false)
            ]
        );
        assert_eq!(
            e.apply(&"a ".repeat(MAX_MATCHES + 1), true, &[]).len(),
            MAX_MATCHES
        );
        let ansi = [span(0..1, None, None, true)];
        assert_eq!(e.apply(&"a".repeat(MAX_LINE_BYTES + 1), true, &ansi), ansi);
    }
}
