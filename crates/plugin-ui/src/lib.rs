//! Bounded native views for tool data. Plugins supply data only, never GPUI elements.
use gpui::{prelude::*, *};
use rustcom_plugin_api::{Note, Panel};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const ROWS: usize = 32;
const LOGS: usize = 64;
const NOTES: usize = 256;
const SECTIONS: usize = 4;
const REFRESH: Duration = Duration::from_millis(100);

fn trim_totals(sections: &mut [Panel], protect: usize) {
    let total: usize = sections.iter().map(|s| s.rows.len()).sum();
    if total > ROWS {
        let mut excess = total - ROWS;
        for i in (0..sections.len())
            .filter(|&i| i != protect)
            .chain(std::iter::once(protect))
        {
            if excess == 0 {
                break;
            }
            let len = sections[i].rows.len();
            let drop = excess.min(len);
            sections[i].rows.truncate(len - drop);
            excess -= drop;
        }
    }
    let total: usize = sections.iter().map(|s| s.logs.len()).sum();
    if total > LOGS {
        let mut excess = total - LOGS;
        for i in (0..sections.len())
            .filter(|&i| i != protect)
            .chain(std::iter::once(protect))
        {
            if excess == 0 {
                break;
            }
            let drop = excess.min(sections[i].logs.len());
            sections[i].logs.drain(..drop);
            excess -= drop;
        }
    }
    let total: usize = sections.iter().map(|s| s.notes.len()).sum();
    if total > NOTES {
        let mut excess = total - NOTES;
        for i in (0..sections.len())
            .filter(|&i| i != protect)
            .chain(std::iter::once(protect))
        {
            if excess == 0 {
                break;
            }
            let drop = excess.min(sections[i].notes.len());
            sections[i].notes.drain(..drop);
            excess -= drop;
        }
    }
}

fn merge(sections: &mut Vec<Panel>, mut next: Panel) {
    // A titled snapshot can clear stale fields after a stream gap.
    let snapshot = !next.title.is_empty();
    let title = next.title;
    let index = match sections.iter().position(|section| section.title == title) {
        Some(index) => index,
        None => {
            if sections.len() >= SECTIONS {
                sections.remove(0);
            }
            sections.push(Panel {
                title: title.clone(),
                ..Panel::default()
            });
            sections.len() - 1
        }
    };
    let target = &mut sections[index];
    if snapshot || !next.rows.is_empty() {
        next.rows.truncate(ROWS);
        target.rows = next.rows;
    }
    target.logs.extend(next.logs);
    target.notes.extend(next.notes);
    trim_totals(sections, index);
}

#[derive(Default)]
pub struct Tools {
    generation: Option<u64>,
    generations: BTreeMap<String, u64>,
    visible: BTreeMap<String, Vec<Panel>>,
    pending: BTreeMap<String, Vec<Panel>>,
    last: Option<Instant>,
}

impl Tools {
    /// Legacy single-session binding (also used by older tests): resets all panels.
    pub fn bind(&mut self, generation: Option<u64>) -> bool {
        if self.generation == generation && self.generations.is_empty() {
            return false;
        }
        *self = Self {
            generation,
            ..Self::default()
        };
        true
    }

    /// Bind one plugin to the generation of its selected shared port. Panels from
    /// other plugins and other ports remain intact. Changing a plugin's generation
    /// clears only that plugin's retained panels.
    pub fn bind_plugin(&mut self, id: &str, generation: Option<u64>) -> bool {
        if self.generations.get(id).copied() == generation {
            if generation.is_none()
                && !self.visible.contains_key(id)
                && !self.pending.contains_key(id)
            {
                return false;
            }
            if generation.is_some() {
                return false;
            }
        }
        match generation {
            Some(generation) => {
                self.generations.insert(id.to_owned(), generation);
            }
            None => {
                self.generations.remove(id);
            }
        }
        self.pending.remove(id);
        self.visible.remove(id);
        true
    }

    pub fn remove(&mut self, id: &str) {
        self.pending.remove(id);
        self.visible.remove(id);
        self.generations.remove(id);
    }

    pub fn push(&mut self, id: String, generation: u64, next: Panel) {
        let expected = self.generations.get(&id).copied().or(self.generation);
        if Some(generation) != expected {
            return;
        }
        merge(self.pending.entry(id).or_default(), next);
    }

    pub fn refresh(&mut self, now: Instant) -> bool {
        if self.pending.is_empty()
            || self
                .last
                .is_some_and(|last| now.duration_since(last) < REFRESH)
        {
            return false;
        }
        self.last = Some(now);
        for (id, pending) in std::mem::take(&mut self.pending) {
            let visible = self.visible.entry(id).or_default();
            for section in pending {
                merge(visible, section);
            }
        }
        true
    }

    /// Titled sections currently retained for a plugin, in arrival order.
    pub fn sections(&self, id: &str) -> &[Panel] {
        self.visible.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn render(&self, id: &str) -> Option<Div> {
        let sections = self.visible.get(id)?;
        if sections.is_empty() {
            return None;
        }
        let mut pane = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_md()
            .bg(rgb(0x10161d))
            .text_size(px(13.));
        for (index, section_data) in sections.iter().enumerate() {
            let title = if section_data.title.is_empty() {
                "输出"
            } else {
                section_data.title.as_str()
            };
            let mut section = div()
                .flex()
                .flex_col()
                .gap_2()
                .when(index > 0, |d| {
                    d.pt_3().border_t_1().border_color(rgb(0x27313c))
                })
                .child(
                    div()
                        .text_color(rgb(0x76bdff))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_owned()),
                );
            if !section_data.rows.is_empty() {
                section = section.child(
                    div()
                        .id(SharedString::from(format!("fields-{id}-{index}")))
                        .max_h(px(168.))
                        .overflow_y_scroll()
                        .children(section_data.rows.iter().map(|[field, value]| {
                            div()
                                .flex()
                                .gap_3()
                                .py_1()
                                .border_b_1()
                                .border_color(rgb(0x27313c))
                                .child(
                                    div()
                                        .w(px(164.))
                                        .flex_shrink_0()
                                        .text_color(rgb(0x95a2b3))
                                        .child(field.clone()),
                                )
                                .child(div().flex_1().min_w_0().child(value.clone()))
                        })),
                );
            }
            if !section_data.logs.is_empty() {
                section = section
                    .child(
                        div()
                            .text_color(rgb(0x95a2b3))
                            .text_size(px(12.))
                            .child(format!(
                                "日志  ·  最近 {} 条，最新在前",
                                section_data.logs.len()
                            )),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("logs-{id}-{index}")))
                            .max_h(px(108.))
                            .overflow_y_scroll()
                            .children(
                                section_data
                                    .logs
                                    .iter()
                                    .rev()
                                    .map(|line| div().py_1().child(line.clone())),
                            ),
                    );
            }
            pane = pane.child(section);
        }
        Some(pane)
    }

    fn matched_notes(
        &self,
        span: Span,
        filter_generation: Option<u64>,
        same_direction: impl Fn(u64) -> bool + Copy,
    ) -> impl Iterator<Item = (&str, &Note)> {
        self.visible
            .iter()
            .filter(move |(id, _)| {
                filter_generation.is_none()
                    || self
                        .generations
                        .get(id.as_str())
                        .copied()
                        .or(self.generation)
                        == filter_generation
            })
            .flat_map(move |(id, sections)| {
                let id = id.as_str();
                sections.iter().flat_map(move |section| {
                    section
                        .notes
                        .iter()
                        .rev()
                        .filter(move |n| span.intersects(n) && same_direction(n.first))
                        .map(move |n| (id, n))
                })
            })
    }

    fn inline_filtered(
        &self,
        filter_generation: Option<u64>,
        offset: usize,
        len: usize,
        events: impl Iterator<Item = (u64, usize)>,
        same_direction: impl Fn(u64) -> bool + Copy,
    ) -> Option<Div> {
        if self.visible.is_empty() {
            return None;
        }
        let span = Span::line(offset, len, events)?;
        let mut notes = self
            .matched_notes(span, filter_generation, same_direction)
            .peekable();
        notes.peek()?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_size(px(12.))
                .font_family("Microsoft YaHei UI")
                .text_color(rgb(0xa9e876))
                .children(
                    notes
                        .take(8)
                        .map(|(id, n)| div().child(format!("{id}  ·  {}", n.text))),
                ),
        )
    }

    /// Match the raw bytes of one displayed line, including any CR/LF suffix.
    pub fn inline(
        &self,
        offset: usize,
        len: usize,
        events: impl Iterator<Item = (u64, usize)>,
        same_direction: impl Fn(u64) -> bool + Copy,
    ) -> Option<Div> {
        self.inline_filtered(None, offset, len, events, same_direction)
    }

    /// Inline notes only from plugins bound to the given port generation, so
    /// annotations from another serial port cannot overlap identical sequence
    /// numbers in the terminal's session.
    pub fn inline_for(
        &self,
        generation: u64,
        offset: usize,
        len: usize,
        events: impl Iterator<Item = (u64, usize)>,
        same_direction: impl Fn(u64) -> bool + Copy,
    ) -> Option<Div> {
        self.inline_filtered(Some(generation), offset, len, events, same_direction)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span((u64, usize), (u64, usize));
impl Span {
    fn line(
        mut offset: usize,
        mut len: usize,
        events: impl Iterator<Item = (u64, usize)>,
    ) -> Option<Self> {
        if len == 0 {
            return None;
        }
        let mut first = None;
        for (seq, bytes) in events {
            if offset >= bytes {
                offset -= bytes;
                continue;
            }
            first.get_or_insert((seq, offset));
            if len <= bytes - offset {
                return Some(Self(first?, (seq, offset + len)));
            }
            len -= bytes - offset;
            offset = 0;
        }
        None
    }
    fn intersects(self, note: &Note) -> bool {
        self.0 < (note.last, note.end) && (note.first, note.start) < self.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(first: u64, start: usize, last: u64, end: usize) -> Note {
        Note {
            first,
            start,
            last,
            end,
            text: "parsed".into(),
        }
    }

    #[core::prelude::v1::test]
    fn multiline_annotations_use_exact_event_byte_ranges() {
        // RX("a\nb") + RX("cd\ne"). The middle line includes the second LF.
        let events = [(4, 3), (5, 4)];
        let middle = Span::line(2, 4, events.into_iter()).unwrap();
        assert_eq!(middle, Span((4, 2), (5, 3)));
        assert!(!middle.intersects(&note(4, 0, 4, 2)));
        assert!(!middle.intersects(&note(5, 3, 5, 4)));
        assert!(middle.intersects(&note(4, 2, 5, 1)));
        assert!(middle.intersects(&note(5, 2, 5, 4)));
        assert_eq!(
            Span::line(3, 1, events.into_iter()),
            Some(Span((5, 0), (5, 1)))
        );
        assert_eq!(Span::line(3, 5, events.into_iter()), None);
    }

    #[core::prelude::v1::test]
    fn fragmented_rx_does_not_annotate_interleaved_tx() {
        let mut tools = Tools::default();
        tools.bind(Some(1));
        tools.push(
            "demo".into(),
            1,
            Panel {
                notes: vec![note(1, 0, 3, 2)],
                ..Panel::default()
            },
        );
        tools.refresh(Instant::now());
        assert!(
            tools
                .inline(0, 1, [(2, 1)].into_iter(), |seq| seq == 2)
                .is_none()
        );
        assert!(
            tools
                .inline(0, 2, [(3, 2)].into_iter(), |seq| seq != 2)
                .is_some()
        );
    }

    #[core::prelude::v1::test]
    fn updates_are_limited_isolated_and_coalesced() {
        let mut tools = Tools::default();
        tools.bind(Some(4));
        let now = Instant::now();
        let panel = |i: usize| Panel {
            rows: vec![["field".into(), i.to_string()]],
            notes: vec![note(1, 0, 1, 1)],
            logs: vec![i.to_string()],
            ..Panel::default()
        };
        tools.push("a".into(), 4, panel(0));
        assert!(tools.refresh(now));
        for i in 1..=300 {
            tools.push("a".into(), 4, panel(i));
        }
        tools.push("b".into(), 4, panel(9));
        assert!(!tools.refresh(now));
        assert_eq!(tools.sections("a")[0].logs.len(), 1);
        assert!(tools.refresh(now + REFRESH));
        let a = tools.sections("a");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].logs.len(), LOGS);
        assert_eq!(a[0].notes.len(), NOTES);
        assert_eq!(a[0].rows[0][1], "300");
        tools.push(
            "a".into(),
            4,
            Panel {
                title: "reset".into(),
                ..Panel::default()
            },
        );
        assert!(tools.refresh(now + REFRESH * 2));
        let a = tools.sections("a");
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].rows[0][1], "300");
        assert_eq!(a[1].title, "reset");
        assert!(a[1].rows.is_empty());
        tools.remove("a");
        assert!(tools.render("a").is_none());
        assert!(tools.render("b").is_some());
        tools.push("b".into(), 4, panel(1));
        tools.bind(Some(5));
        tools.push("a".into(), 4, panel(2));
        assert!(!tools.refresh(now + REFRESH * 2));
        assert!(tools.visible.is_empty());
    }

    #[core::prelude::v1::test]
    fn command_section_survives_observer_updates() {
        let mut tools = Tools::default();
        tools.bind(Some(2));
        let now = Instant::now();
        tools.push(
            "demo".into(),
            2,
            Panel {
                title: "状态日志".into(),
                rows: vec![["模式".into(), "文本".into()]],
                logs: vec!["状态：就绪".into()],
                notes: vec![Note {
                    first: 1,
                    start: 0,
                    last: 1,
                    end: 4,
                    text: "日志".into(),
                }],
            },
        );
        assert!(tools.refresh(now));
        tools.push(
            "demo".into(),
            2,
            Panel {
                title: "设备信息".into(),
                rows: vec![["来源".into(), "内置模拟".into()]],
                logs: vec!["查询完成".into()],
                notes: vec![],
            },
        );
        tools.push(
            "demo".into(),
            2,
            Panel {
                title: "状态日志".into(),
                rows: vec![
                    ["模式".into(), "文本".into()],
                    ["阶段".into(), "运行".into()],
                ],
                logs: vec!["阶段：运行".into()],
                notes: vec![Note {
                    first: 2,
                    start: 0,
                    last: 2,
                    end: 4,
                    text: "阶段".into(),
                }],
            },
        );
        assert!(tools.refresh(now + REFRESH));
        let sections = tools.sections("demo");
        assert_eq!(sections.len(), 2);
        let command = sections
            .iter()
            .find(|section| section.title == "设备信息")
            .unwrap();
        let observer = sections
            .iter()
            .find(|section| section.title == "状态日志")
            .unwrap();
        assert_eq!(
            command.rows,
            vec![["来源".to_string(), "内置模拟".to_string()]]
        );
        assert_eq!(command.logs, vec!["查询完成".to_string()]);
        assert_eq!(observer.rows.len(), 2);
        assert_eq!(observer.rows[1][1], "运行");
        assert_eq!(observer.logs.len(), 2);
        assert!(tools.render("demo").is_some());
        assert!(tools.inline(0, 4, [(1, 4)].into_iter(), |_| true).is_some());
        assert!(tools.inline(0, 2, [(2, 4)].into_iter(), |_| true).is_some());

        // A later command update keeps the observer section and both annotate independently.
        tools.push(
            "demo".into(),
            2,
            Panel {
                title: "设备信息".into(),
                rows: vec![["版本".into(), "1.2".into()]],
                logs: vec!["刷新".into()],
                notes: vec![Note {
                    first: 2,
                    start: 0,
                    last: 2,
                    end: 4,
                    text: "刷新".into(),
                }],
            },
        );
        assert!(tools.refresh(now + REFRESH * 2));
        let sections = tools.sections("demo");
        let command = sections
            .iter()
            .find(|section| section.title == "设备信息")
            .unwrap();
        let observer = sections
            .iter()
            .find(|section| section.title == "状态日志")
            .unwrap();
        assert_eq!(command.rows[0][0], "版本");
        assert_eq!(observer.rows.len(), 2);
        let span = Span::line(0, 2, [(2, 4)].into_iter()).unwrap();
        let matched: Vec<_> = tools
            .matched_notes(span, None, |_| true)
            .map(|(id, note)| (id, note.text.as_str()))
            .collect();
        assert_eq!(matched, vec![("demo", "阶段"), ("demo", "刷新")]);

        // Clearing rows in one titled section leaves the other section untouched.
        tools.push(
            "demo".into(),
            2,
            Panel {
                title: "状态日志".into(),
                rows: vec![],
                ..Panel::default()
            },
        );
        assert!(tools.refresh(now + REFRESH * 3));
        let sections = tools.sections("demo");
        assert!(
            sections
                .iter()
                .find(|section| section.title == "状态日志")
                .unwrap()
                .rows
                .is_empty()
        );
        assert_eq!(
            sections
                .iter()
                .find(|section| section.title == "设备信息")
                .unwrap()
                .rows[0][1],
            "1.2"
        );
    }

    #[core::prelude::v1::test]
    fn sections_and_totals_are_capped() {
        let mut tools = Tools::default();
        tools.bind(Some(1));
        let now = Instant::now();
        for i in 0..6 {
            tools.push(
                "p".into(),
                1,
                Panel {
                    title: format!("s{i}"),
                    rows: (0..40)
                        .map(|r| [format!("f{r}"), format!("s{i}-{r}")])
                        .collect(),
                    logs: (0..30).map(|l| format!("s{i}-log{l}")).collect(),
                    notes: (0..100)
                        .map(|n| Note {
                            first: 1,
                            start: 0,
                            last: 1,
                            end: 1,
                            text: format!("s{i}-{n}"),
                        })
                        .collect(),
                },
            );
        }
        let pending = &tools.pending["p"];
        assert!(pending.len() <= SECTIONS);
        assert_eq!(pending.len(), SECTIONS);
        assert!(pending.iter().map(|s| s.rows.len()).sum::<usize>() <= ROWS);
        assert!(pending.iter().map(|s| s.logs.len()).sum::<usize>() <= LOGS);
        assert!(pending.iter().map(|s| s.notes.len()).sum::<usize>() <= NOTES);
        assert!(tools.refresh(now));
        let sections = tools.sections("p");
        assert_eq!(sections.len(), SECTIONS);
        assert!(sections.iter().all(|s| s.title != "s0" && s.title != "s1"));
        assert!(sections.iter().any(|s| s.title == "s2"));
        assert!(sections.iter().any(|s| s.title == "s5"));
        assert!(sections.iter().map(|s| s.rows.len()).sum::<usize>() <= ROWS);
        assert!(sections.iter().map(|s| s.logs.len()).sum::<usize>() <= LOGS);
        assert!(sections.iter().map(|s| s.notes.len()).sum::<usize>() <= NOTES);
        let newest = sections.iter().find(|s| s.title == "s5").unwrap();
        assert_eq!(newest.rows.len(), ROWS);
        assert_eq!(newest.logs.len(), 30);
    }
}

#[cfg(test)]
mod multi_generation_tests {
    use super::*;

    #[core::prelude::v1::test]
    fn panels_and_annotations_are_isolated_per_plugin_generation() {
        let mut tools = Tools::default();
        tools.bind_plugin("com1-plugin", Some(5));
        tools.bind_plugin("com2-plugin", Some(6));
        let panel = Panel {
            notes: vec![Note {
                first: 1,
                last: 1,
                start: 0,
                end: 1,
                text: "com2-only".into(),
            }],
            ..Panel::default()
        };
        tools.push("com2-plugin".into(), 6, panel);
        tools.refresh(Instant::now());
        assert!(
            tools
                .inline_for(5, 0, 1, [(1, 1)].into_iter(), |_| true)
                .is_none()
        );
        assert!(
            tools
                .inline_for(6, 0, 1, [(1, 1)].into_iter(), |_| true)
                .is_some()
        );
        assert!(tools.inline(0, 1, [(1, 1)].into_iter(), |_| true).is_some());
        // Rebinding one plugin does not clear panels retained for another port.
        assert!(tools.bind_plugin("com1-plugin", Some(7)));
        assert!(tools.sections("com1-plugin").is_empty());
        tools.bind_plugin("com2-plugin", Some(6));
        assert!(!tools.sections("com2-plugin").is_empty());
        tools.bind_plugin("com2-plugin", None);
        assert!(tools.sections("com2-plugin").is_empty());
    }
}
