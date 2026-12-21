use super::*;
use std::cell::RefCell;

// Cumulative row ends let head eviction and tail replacement leave other blocks intact.
#[derive(Default)]
pub(super) struct Minimap {
    base: usize,
    ends: VecDeque<usize>,
    dragging: bool,
    overview: RefCell<Option<Overview>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OverviewKey {
    n: usize,
    bins: usize,
    height_bits: u32,
    front: u64,
    back: u64,
    len: usize,
    base: usize,
    colors: u64,
    light: bool,
    mode: u8,
    only: bool,
    current: Option<(u64, usize, usize)>,
    rows: RowsFingerprint,
}
type FindRow = (u64, usize);
type RowsFingerprint = (usize, Option<FindRow>, Option<FindRow>);
struct Overview {
    key: OverviewKey,
    bars: Vec<MapBar>,
}
#[derive(Clone, Copy)]
struct MapBar {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Rgba,
}
impl Minimap {
    fn push(&mut self, block: &uart::Block) {
        let rows = block
            .text
            .split('\n')
            .take(uart::MAX_VISIBLE_LINES + 1)
            .count();
        self.ends
            .push_back(self.ends.back().copied().unwrap_or(self.base) + rows);
    }
    pub(super) fn rebuild(&mut self, blocks: &VecDeque<uart::Block>) {
        self.base = 0;
        self.ends.clear();
        self.dragging = false;
        self.overview.take();
        for b in blocks {
            self.push(b);
        }
    }
    pub(super) fn update(&mut self, change: PushResult, blocks: &VecDeque<uart::Block>) {
        self.overview.take();
        match change {
            PushResult::Unchanged => return,
            PushResult::Joined => {
                self.ends.pop_back();
            }
            PushResult::Evicted => self.base = self.ends.pop_front().unwrap(),
            PushResult::Appended => {}
        }
        self.push(blocks.back().unwrap());
    }
    fn start(&self, ix: usize) -> usize {
        if ix == 0 {
            0
        } else {
            self.ends[ix - 1] - self.base
        }
    }
    fn locate(&self, row: usize) -> (usize, usize) {
        let ix = self.ends.partition_point(|&end| end <= self.base + row);
        (ix, row - self.start(ix))
    }
}

fn target(fraction: f32, count: usize) -> Option<usize> {
    count
        .checked_sub(1)
        .map(|last| ((fraction.clamp(0., 1.) * count as f32) as usize).min(last))
}

impl Desktop {
    fn map_scroll(&self) -> &ListState {
        if self.binary {
            &self.hex_scroll
        } else {
            self.text_scroll()
        }
    }
    pub(super) fn map_len(&self) -> usize {
        if self.binary {
            self.blocks.blocks().len()
        } else if self.find.only {
            self.find.rows.len()
        } else {
            self.minimap.start(self.minimap.ends.len())
        }
    }
    fn map_key(&self, row: usize) -> (u64, usize) {
        if self.binary {
            return self
                .blocks
                .blocks()
                .get(row)
                .map_or((0, 0), |block| (block.seq, 0));
        }
        if self.find.only {
            return self.find.rows[row];
        }
        let (ix, line) = self.minimap.locate(row);
        (self.blocks.blocks()[ix].seq, line)
    }
    // Drawing and hit testing must choose the same hit in a compressed bin.
    pub(super) fn sample_key(&self, i: usize, bins: usize, n: usize) -> (u64, usize) {
        let first = self.map_key(i * n / bins);
        let hits = &self.colors.index.hits;
        if self.find.only || hits.is_empty() {
            return first;
        }
        let last = self.map_key((i + 1) * n / bins - 1);
        if let Some((s, l, _)) = self.find.current
            && (first..=last).contains(&(s, l))
        {
            return (s, l);
        }
        let pos = hits.partition_point(|&(s, l, _)| (s, l) < first);
        if let Some(&(s, l, _)) = hits.get(pos)
            && (s, l) <= last
        {
            return (s, l);
        }
        first
    }
    pub(super) fn seek_map(&mut self, y: Pixels) {
        let bounds = self.map_scroll().viewport_bounds();
        if bounds.size.height <= px(0.) {
            return;
        }
        let n = self.map_len();
        let bins = n.min(f32::from(bounds.size.height) as usize);
        let fraction = (y - bounds.top()) / bounds.size.height;
        let Some(i) = target(fraction, bins) else {
            return;
        };
        self.follow = false;
        if self.binary || self.find.only {
            self.map_scroll().scroll_to(ListOffset {
                item_ix: target(fraction, n).unwrap(),
                ..Default::default()
            });
        } else {
            let (seq, line) = self.sample_key(i, bins, n);
            if let Ok(ix) = self.blocks.blocks().binary_search_by_key(&seq, |b| b.seq) {
                self.scroll_to_line(ix, line);
            }
        }
    }
    pub(super) fn log_map(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        div()
            .w(px(78.))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.minimap.dragging = true;
                    s.seek_map(e.position.y);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.minimap.dragging && e.pressed_button == Some(MouseButton::Left) {
                    s.seek_map(e.position.y);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.minimap.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.minimap.dragging = false),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        view.read(cx).paint_map(bounds, window);
                    },
                )
                .size_full(),
            )
    }
    // Use measured list items after layout. Detail panels occupy space in the
    // viewport but do not create extra searchable lines in the overview.
    fn map_viewport(&self, count: usize) -> (usize, usize) {
        let list = self.map_scroll();
        let top = list.logical_scroll_top();
        let viewport = list.viewport_bounds();
        let mut first = count.saturating_sub(1);
        let mut end = first + 1;
        for ix in top.item_ix..list.item_count() {
            let Some(b) = list.bounds_for_item(ix) else {
                break;
            };
            if b.top() >= viewport.bottom() {
                break;
            }
            let (start, stop) = if self.binary || self.find.only {
                (ix, ix + 1)
            } else {
                (self.minimap.start(ix), self.minimap.start(ix + 1))
            };
            if ix == top.item_ix {
                first = (start + ((viewport.top() - b.top()) / px(22.)) as usize).min(stop - 1);
            }
            end = (start + ((viewport.bottom() - b.top()) / px(22.)).ceil() as usize).min(stop);
        }
        (first, end.max(first + 1))
    }
    fn overview_key(&self, height: f32, bins: usize, n: usize) -> OverviewKey {
        let (front, back, len) = if self.binary {
            (
                self.blocks.blocks().front().map_or(0, |block| block.seq),
                self.blocks
                    .blocks()
                    .back()
                    .map_or(0, |block| block.last_seq()),
                self.blocks.blocks().len(),
            )
        } else {
            (
                self.blocks.blocks().front().map_or(0, |b| b.seq),
                self.blocks.blocks().back().map_or(0, |b| b.last_seq()),
                self.blocks.blocks().len(),
            )
        };
        OverviewKey {
            n,
            bins,
            height_bits: height.to_bits(),
            front,
            back,
            len,
            base: self.minimap.base,
            colors: self.colors.revision,
            light: appearance::is_light(),
            mode: if self.binary {
                1
            } else if self.find.only {
                2
            } else {
                0
            },
            only: self.find.only,
            current: self.find.current,
            rows: (
                self.find.rows.len(),
                self.find.rows.first().copied(),
                self.find.rows.last().copied(),
            ),
        }
    }
    fn paint_map(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let n = self.map_len();
        let height = f32::from(bounds.size.height);
        let bins = n.min(height as usize);
        if bins == 0 {
            return;
        }
        let key = self.overview_key(height, bins, n);
        if self
            .minimap
            .overview
            .borrow()
            .as_ref()
            .is_none_or(|cached| cached.key != key)
        {
            let bars = self.build_overview(height, bins, n);
            *self.minimap.overview.borrow_mut() = Some(Overview { key, bars });
        }
        let mut bar = |x: f32, y: f32, w: f32, h: f32, color: Rgba| {
            window.paint_quad(fill(
                Bounds::new(bounds.origin + point(px(x), px(y)), size(px(w), px(h))),
                color,
            ));
        };
        if let Some(cached) = self.minimap.overview.borrow().as_ref() {
            for b in &cached.bars {
                bar(b.x, b.y, b.w, b.h, b.color);
            }
        }
        let (first, end) = self.map_viewport(n);
        let thumb = (height * (end - first) as f32 / n as f32)
            .max(7.)
            .min(height);
        let y = (height * first as f32 / n as f32).min(height - thumb);
        bar(0., y, 77., thumb, rgba(0x92bfff38));
        bar(0., y, 2., thumb, rgb(BLUE));
    }
    /// Build one bounded sample per vertical pixel. Unchanged content reuses this cache,
    /// including while scrolling and dragging; data, colors and search invalidate it.
    fn build_overview(&self, height: f32, bins: usize, n: usize) -> Vec<MapBar> {
        let mut bars = Vec::with_capacity(bins * 5);
        let step = height / bins as f32;
        let h = (step * 0.78).clamp(1., 2.);
        let mut push = |x: f32, y: f32, w: f32, color: u32| {
            bars.push(MapBar {
                x,
                y,
                w,
                h,
                color: rgb(color),
            });
        };
        for i in 0..bins {
            let row = i * n / bins;
            let y = i as f32 * step + (step - h) / 2.;
            if self.binary {
                let block = &self.blocks.blocks()[row];
                let color = if block.dir == Direction::Rx { GREEN } else { BLUE };
                push(4., y, (block.bytes.len().min(32) * 2) as f32, color);
                continue;
            }
            let (seq, line) = self.sample_key(i, bins, n);
            let blocks = self.blocks.blocks();
            let Ok(ix) = blocks.binary_search_by_key(&seq, |b| b.seq) else {
                continue;
            };
            let block = &blocks[ix];
            let painted = self.colors.line(block, line);
            let text = painted
                .map(|p| p.text.as_str())
                .unwrap_or_else(|| block.text.split('\n').nth(line).unwrap_or(""));
            let direction = if block.dir == Direction::Rx {
                GREEN
            } else {
                BLUE
            };
            push(2., y, 2., direction);
            let mut spans = painted.into_iter().flat_map(|p| &p.spans).peekable();
            let mut run = None;
            let mut start = 0;
            for (column, (byte, ch)) in text
                .char_indices()
                .take(96)
                .chain([(text.len(), ' ')])
                .enumerate()
            {
                while spans.peek().is_some_and(|s| s.range.end <= byte) {
                    spans.next();
                }
                let fg = spans
                    .peek()
                    .filter(|s| s.range.contains(&byte))
                    .and_then(|s| s.style.fg)
                    .unwrap_or(if block.dir == Direction::Rx {
                        DIM
                    } else {
                        BLUE
                    });
                let next = (!ch.is_whitespace()).then_some(fg);
                if next != run {
                    if let Some(c) = run {
                        push(
                            6. + start as f32 * 0.68,
                            y,
                            (column - start) as f32 * 0.68,
                            c,
                        );
                    }
                    start = column;
                    run = next;
                }
            }
            if self.find.only || painted.is_some_and(|p| !p.hits.is_empty()) {
                let active = self
                    .find
                    .current
                    .is_some_and(|(s, l, _)| (s, l) == (seq, line));
                push(72., y, 4., if active { TEXT } else { 0xffbb50 });
            }
        }
        bars
    }
}
#[cfg(test)]
mod tests {
    use super::{Direction, Duration, Event, Minimap, PushResult, VecDeque, target, uart};
    #[test]
    fn navigation_clamps_edges() {
        assert_eq!(target(0., 0), None);
        assert_eq!(target(-0.1, 512), Some(0));
        assert_eq!(target(0.5, 512), Some(256));
        assert_eq!(target(1., 512), Some(511));
    }
    #[test]
    fn joined_evicted_and_collapsed_rows_match_rebuild() {
        let mut map = Minimap::default();
        let mut blocks = uart::TextBlocks::default();
        for (seq, bytes) in [
            (0, b"one\n".to_vec()),
            (1, b"two".to_vec()),
            (2, b"a\n".repeat(200)),
        ] {
            let change = blocks.push(
                &Event::recorded(seq, Duration::ZERO, Direction::Rx, bytes),
                if seq == 2 { 0 } else { 100 },
            );
            map.update(change, blocks.blocks());
        }
        assert_eq!(map.locate(1), (0, 1));
        assert_eq!(map.locate(2), (1, 0));
        assert_eq!(map.start(2), 3 + uart::MAX_VISIBLE_LINES);
        let mut retained = blocks.blocks().clone();
        retained.rotate_left(1);
        map.update(PushResult::Evicted, &retained);
        let mut rebuilt = Minimap::default();
        rebuilt.rebuild(&retained);
        for i in 0..rebuilt.start(2) {
            assert_eq!(map.locate(i), rebuilt.locate(i));
        }
        map.rebuild(&VecDeque::new());
        assert_eq!(map.start(0), 0);
    }
}
