use super::*;
use rustcom_analysis::{
    highlight::Search,
    stream::{Anchor, Line, Lines},
};

type Row = (u64, usize);
const LIMIT: usize = 50_000;

// Only changed lines enter the index. A split match has one owner but can
// contribute several rows to the filtered view.
#[derive(Default)]
pub(super) struct Index {
    rows: BTreeSet<Row>,
    fragments: usize,
    limited: bool,
    pub(super) hits: Vec<Anchor>,
}
impl Index {
    pub(super) fn remove(&mut self, key: Row, old: &Line) {
        if self.rows.remove(&key) {
            self.fragments -= old.hits.len();
        }
    }
    pub(super) fn replace(&mut self, cache: &mut Lines, key: Row, mut line: Line, first: u64) {
        if key.0 < first {
            return;
        }
        if let Some(old) = cache.get(&key) {
            self.remove(key, old);
        }
        line.hits.retain(|h| h.anchor.0 >= first);
        self.limited |= line.limited;
        if !line.hits.is_empty() {
            self.rows.insert(key);
            self.fragments += line.hits.len();
        }
        cache.insert(key, line);
        while self.fragments > LIMIT {
            let Some(k) = self.rows.pop_first() else {
                break;
            };
            let old = cache.get_mut(&k).unwrap();
            self.fragments -= old.hits.len();
            old.hits = Vec::new();
            self.limited = true;
        }
    }
    pub(super) fn sync(&mut self, cache: &mut Lines) {
        self.hits.clear();
        self.rows.retain(|key| {
            let row = cache.get_mut(key).unwrap();
            let before = row.hits.len();
            row.hits.retain(|h| {
                let (seq, line, _) = h.anchor;
                if (seq, line) == *key {
                    self.hits.push(h.anchor);
                    true
                } else {
                    self.hits.binary_search(&h.anchor).is_ok()
                }
            });
            self.fragments -= before - row.hits.len();
            !row.hits.is_empty()
        });
    }
}

pub(super) struct Find {
    pub(super) input: Entity<InputState>,
    pub(super) query: Option<Search>,
    pattern: String,
    regex: bool,
    case: bool,
    dir: Option<bool>,
    error: Option<String>,
    pub(super) only: bool,
    pub(super) current: Option<Anchor>,
    pub(super) rows: Vec<Row>,
    pub(super) scroll: ListState,
}
impl Find {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入搜索内容，按 Enter 查找"));
        cx.subscribe(&input, |s, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && s.page == Page::Terminal {
                s.submit_find(cx);
                cx.notify();
            }
        })
        .detach();
        Self {
            input,
            query: None,
            pattern: String::new(),
            regex: false,
            case: false,
            dir: None,
            error: None,
            only: false,
            current: None,
            rows: Vec::new(),
            scroll: ListState::new(0, ListAlignment::Top, px(400.)),
        }
    }
    pub(super) fn reset(&mut self) {
        self.current = None;
        self.rows.clear();
        self.scroll.reset(0);
    }
    fn update(&mut self, index: &Index, follow: bool) {
        if self
            .current
            .is_some_and(|a| index.hits.binary_search(&a).is_err())
        {
            self.current = None;
        }
        let rows: Vec<_> = index.rows.iter().copied().collect();
        if self.rows == rows {
            return;
        }
        let prefix = self
            .rows
            .iter()
            .zip(&rows)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = self.rows[prefix..]
            .iter()
            .rev()
            .zip(rows[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        self.scroll.splice(
            prefix..self.rows.len() - suffix,
            rows.len() - prefix - suffix,
        );
        self.rows = rows;
        if self.only && follow {
            self.scroll.scroll_to_end();
        }
    }
}
impl Desktop {
    pub(super) fn text_scroll(&self) -> &ListState {
        if self.find.only {
            &self.find.scroll
        } else {
            &self.block_scroll
        }
    }
    pub(super) fn refresh_colors(&mut self) -> bool {
        let changed = self.colors.tick(self.blocks.blocks());
        if changed && self.find.query.is_some() {
            self.find.update(&self.colors.index, self.follow);
        }
        changed
    }
    pub(super) fn submit_find(&mut self, cx: &Context<Self>) {
        let pattern = self.find.input.read(cx).value().to_string();
        self.search_for(pattern);
    }
    pub(super) fn search_for(&mut self, pattern: String) {
        let f = &mut self.find;
        let query = if pattern.is_empty() {
            None
        } else {
            match Search::compile(&pattern, f.regex, !f.case, f.dir) {
                Ok(q) => Some(q),
                Err(e) => {
                    f.error = Some(e);
                    return;
                }
            }
        };
        f.error = None;
        f.reset();
        f.query = query.clone();
        f.pattern = pattern;
        if query.is_none() {
            f.only = false;
        } else {
            self.binary = false;
        }
        self.colors.set_search(query);
        self.refresh_colors();
        if self.follow && !self.binary {
            self.text_scroll().scroll_to_end();
        }
    }
    pub(super) fn toggle_filter(&mut self) {
        self.binary = false;
        self.find.only = !self.find.only;
        if let Some(anchor) = self.find.current {
            self.go_hit(anchor);
        } else if self.follow {
            self.text_scroll().scroll_to_end();
        }
    }
    pub(super) fn move_hit(&mut self, next: bool) {
        let hits = &self.colors.index.hits;
        let n = hits.len();
        if n == 0 {
            return;
        }
        let at = self.find.current.and_then(|a| hits.binary_search(&a).ok());
        let i = if next {
            at.map_or(0, |i| (i + 1) % n)
        } else {
            at.map_or(n - 1, |i| (i + n - 1) % n)
        };
        self.go_hit(hits[i]);
    }
    fn go_hit(&mut self, anchor: Anchor) {
        let (seq, line, _) = anchor;
        let Ok(ix) = self.blocks.blocks().binary_search_by_key(&seq, |b| b.seq) else {
            return;
        };
        if self.colors.index.hits.binary_search(&anchor).is_err() {
            return;
        }
        self.follow = false;
        self.binary = false;
        self.find.current = Some(anchor);
        if self.find.only {
            if let Ok(item_ix) = self.find.rows.binary_search(&(seq, line)) {
                self.find.scroll.scroll_to(ListOffset {
                    item_ix,
                    ..Default::default()
                });
            }
        } else {
            self.scroll_to_line(ix, line);
        }
    }
    pub(super) fn scroll_to_line(&mut self, ix: usize, line: usize) {
        let seq = self.blocks.blocks()[ix].seq;
        // Expanded detail panels have variable heights. Collapse preceding
        // details in this block so the 22 px row offset stays exact.
        let mut changed = false;
        for i in 0..line {
            changed |= self.text_rows.0.remove(&(seq, i));
        }
        if changed {
            self.block_scroll.remeasure_items(ix..ix + 1);
            self.find.scroll.reset(self.find.rows.len());
        }
        self.block_scroll.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(line as f32 * 22.),
        });
    }
    pub(super) fn find_panel(&self, cx: &Context<Self>) -> Div {
        let f = &self.find;
        let index = &self.colors.index;
        let hits = &index.hits;
        let mut dirs = row().gap_1();
        for (label, dir) in [("全部", None), ("RX", Some(true)), ("TX", Some(false))] {
            dirs = dirs.child(Self::segment(
                cx,
                label,
                label,
                f.dir == dir,
                true,
                move |s, _, cx| {
                    s.find.dir = dir;
                    s.submit_find(cx);
                },
            ));
        }
        let mut pane = col()
            .gap_2()
            .child(muted("搜索串口文本 · Enter 应用"))
            .child(Input::new(&f.input))
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(Self::segment(
                        cx,
                        "find-case",
                        "区分大小写",
                        f.case,
                        true,
                        |s, _, cx| {
                            s.find.case ^= true;
                            s.submit_find(cx);
                        },
                    ))
                    .child(Self::segment(
                        cx,
                        "find-regex",
                        "正则",
                        f.regex,
                        true,
                        |s, _, cx| {
                            s.find.regex ^= true;
                            s.submit_find(cx);
                        },
                    )),
            )
            .child(dirs)
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(Self::segment(
                        cx,
                        "find-go",
                        "查找",
                        true,
                        true,
                        |s, _, cx| s.submit_find(cx),
                    ))
                    .child(Self::segment(
                        cx,
                        "find-reset",
                        "清除",
                        false,
                        true,
                        |s, w, cx| {
                            s.find.input.update(cx, |i, cx| i.set_value("", w, cx));
                            s.search_for(String::new());
                        },
                    ))
                    .child(Self::segment(
                        cx,
                        "find-filter",
                        "只看命中行",
                        f.only,
                        f.query.is_some(),
                        |s, _, _| s.toggle_filter(),
                    )),
            );
        if let Some(error) = &f.error {
            pane = pane
                .child(muted(error.clone()).text_color(rgb(0xff8989)))
                .child(muted("未应用。保留上次有效的搜索结果。"));
        }
        if f.query.is_none() {
            return pane.child(muted(
                "可搜索跨读取的文本，HEX 与 CSV 始终保留全部原始记录。",
            ));
        }
        let current = f.current.and_then(|a| hits.binary_search(&a).ok());
        let progress = if self.colors.busy() {
            " · 更新中"
        } else {
            ""
        };
        pane = pane
            .child(div().truncate().child(format!("当前搜索  {}", f.pattern)))
            .child(muted(format!(
                "{} / {} 处 · {} 行{}",
                current.map_or(0, |i| i + 1),
                hits.len(),
                f.rows.len(),
                progress
            )))
            .child(
                row()
                    .gap_1()
                    .child(Self::segment(
                        cx,
                        "prev-hit",
                        "上一个",
                        false,
                        !hits.is_empty(),
                        |s, _, _| s.move_hit(false),
                    ))
                    .child(Self::segment(
                        cx,
                        "next-hit",
                        "下一个",
                        false,
                        !hits.is_empty(),
                        |s, _, _| s.move_hit(true),
                    )),
            );
        if index.limited {
            pane = pane.child(muted("已达到检索上限，仅显示部分命中。请缩小范围。"));
        }
        if self.binary {
            pane = pane.child(muted("HEX 显示全部数据，定位时切回文本。"));
        }
        let start = current.unwrap_or(0) / 12 * 12;
        for (i, &a) in hits.iter().enumerate().skip(start).take(12) {
            let (seq, line, offset) = a;
            let Some(l) = self.colors.cached(seq, line) else {
                continue;
            };
            let left = l.text[..offset]
                .char_indices()
                .rev()
                .nth(7)
                .map_or(0, |(n, _)| n);
            let snippet: String = l.text[left..].chars().take(56).collect();
            pane = pane.child(
                col()
                    .id(("hit", i))
                    .p_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if current == Some(i) { 0x34472e } else { BG }))
                    .hover(|d| d.bg(rgb(LINE)))
                    .child(muted(format!("{}  ·  #{}  第 {} 行", i + 1, seq, line + 1)))
                    .child(div().truncate().child(snippet))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.go_hit(a);
                        cx.notify();
                    })),
            );
        }
        pane
    }
}

#[cfg(test)]
mod tests {
    use super::{Index, LIMIT, Line, Lines};
    use rustcom_analysis::stream::Hit;

    fn row(owner: u64, n: usize) -> Line {
        Line {
            text: "x".repeat(n),
            spans: vec![],
            limited: false,
            hits: (0..n)
                .map(|i| Hit {
                    anchor: (owner, 0, i),
                    range: i..i + 1,
                })
                .collect(),
        }
    }

    #[test]
    fn replaced_or_evicted_owner_drops_continuations() {
        let mut index = Index::default();
        let mut cache = Lines::default();
        for evict in [false, true] {
            index.replace(&mut cache, (1, 0), row(1, 1), 1);
            index.replace(&mut cache, (2, 0), row(1, 1), 1);
            index.sync(&mut cache);
            assert_eq!(index.hits, [(1, 0, 0)]);
            assert_eq!(index.rows.len(), 2);
            if evict {
                index.remove((1, 0), &cache.remove(&(1, 0)).unwrap());
            } else {
                index.replace(&mut cache, (1, 0), row(1, 0), 1);
            }
            index.sync(&mut cache);
            assert!(index.rows.is_empty() && index.hits.is_empty());
            assert_eq!(index.fragments, 0);
        }
    }

    #[test]
    fn index_budget_retains_recent_rows() {
        let mut index = Index::default();
        let mut cache = Lines::default();
        for seq in 1..=(LIMIT / 100 + 1) as u64 {
            index.replace(&mut cache, (seq, 0), row(seq, 100), 1);
        }
        index.sync(&mut cache);
        assert!(index.limited);
        assert_eq!(index.hits.len(), LIMIT);
        assert_eq!(index.hits[0], (2, 0, 0));
        assert_eq!(cache[&(1, 0)].text.len(), 100);
    }
}
