//! Selection belongs to the rendered native text layouts, not an invisible text copy.
use gpui::prelude::*;
use gpui::*;
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};
#[derive(Clone)]
pub struct Scope {
    pub text_system: std::sync::Arc<TextSystem>,
    pub state: Rc<RefCell<TextSelection>>,
    pub session: String,
    pub turn: String,
    pub surface: String,
    pub separator: &'static str,
    pub changed: Rc<dyn Fn(&mut Window, &mut App)>,
}
#[derive(Clone)]
struct Block {
    session: String,
    turn: String,
    order: usize,
    text: String,
    layout: TextLayout,
    separator: String,
    frame: u64,
}
#[derive(Clone, Default)]
pub struct Position {
    pub block: String,
    pub index: usize,
}
#[derive(Default)]
pub struct TextSelection {
    blocks: HashMap<String, Block>,
    pub anchor: Option<Position>,
    pub head: Option<Position>,
    pub dragging: bool,
    pub markers: HashMap<String, (Position, Position)>,
    frame: u64,
    next_order: usize,
}
#[derive(Clone)]
pub struct Selected {
    pub text: String,
    pub session: String,
    pub turn: String,
    pub rect: Bounds<Pixels>,
    pub anchor: Position,
    pub head: Position,
}
impl TextSelection {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.next_order = 0;
        let frame = self.frame;
        self.blocks.retain(|_, b| b.frame + 1 >= frame);
    }
    pub fn clear(&mut self) {
        self.anchor = None;
        self.head = None;
        self.dragging = false;
    }
    fn ordered(&self, a: &Position, b: &Position) -> Option<(Position, Position)> {
        let aa = self.blocks.get(&a.block)?;
        let bb = self.blocks.get(&b.block)?;
        if aa.session != bb.session || aa.turn != bb.turn {
            return None;
        }
        Some(if (aa.order, a.index) <= (bb.order, b.index) {
            (a.clone(), b.clone())
        } else {
            (b.clone(), a.clone())
        })
    }
    fn range_between(&self, key: &str, a: &Position, b: &Position) -> Option<Range<usize>> {
        let (a, b) = self.ordered(a, b)?;
        let block = self.blocks.get(key)?;
        let first = self.blocks.get(&a.block)?;
        let last = self.blocks.get(&b.block)?;
        if block.session != first.session
            || block.turn != first.turn
            || block.order < first.order
            || block.order > last.order
        {
            return None;
        }
        let start = if key == a.block {
            a.index.min(block.text.len())
        } else {
            0
        };
        let end = if key == b.block {
            b.index.min(block.text.len())
        } else {
            block.text.len()
        };
        (end > start).then_some(start..end)
    }
    pub fn ranges(&self, key: &str) -> Vec<Range<usize>> {
        let mut result = vec![];
        if let (Some(a), Some(b)) = (&self.anchor, &self.head) {
            if let Some(r) = self.range_between(key, a, b) {
                result.push(r)
            }
        }
        for (a, b) in self.markers.values() {
            if let Some(r) = self.range_between(key, a, b) {
                result.push(r)
            }
        }
        result
    }
    pub fn selected(&self) -> Option<Selected> {
        self.selected_between(self.anchor.as_ref()?, self.head.as_ref()?)
    }
    pub fn marker(&self, id: &str) -> Option<Selected> {
        let (a, b) = self.markers.get(id)?;
        self.selected_between(a, b)
    }
    fn selected_between(&self, a: &Position, b: &Position) -> Option<Selected> {
        let (a, b) = self.ordered(a, b)?;
        let first = self.blocks.get(&a.block)?;
        let last = self.blocks.get(&b.block)?;
        let mut blocks = self
            .blocks
            .iter()
            .filter(|(_, v)| {
                v.session == first.session
                    && v.turn == first.turn
                    && v.order >= first.order
                    && v.order <= last.order
            })
            .collect::<Vec<_>>();
        blocks.sort_by_key(|(_, v)| v.order);
        let mut values = vec![];
        let mut rect: Option<Bounds<Pixels>> = None;
        for (key, block) in blocks {
            let Some(range) = self.range_between(key, &a, &b) else {
                continue;
            };
            let text = block.text.get(range.clone())?;
            values.push((text, block.separator.as_str()));
            let start = block.layout.position_for_index(range.start)?;
            let end = block.layout.position_for_index(range.end)?;
            let height = block.layout.line_height();
            let bounds = block.layout.bounds();
            let r = if start.y == end.y {
                Bounds::new(start, size((end.x - start.x).max(px(1.)), height))
            } else {
                Bounds::new(
                    point(bounds.left(), start.y),
                    size(bounds.size.width, end.y - start.y + height),
                )
            };
            rect = Some(if let Some(old) = rect {
                old.union(&r)
            } else {
                r
            });
        }
        let mut text = String::new();
        for (i, (part, separator)) in values.into_iter().enumerate() {
            if i > 0 {
                text.push_str(separator)
            }
            text.push_str(part)
        }
        let text = text.trim().to_string();
        if text.is_empty() {
            return None;
        }
        Some(Selected {
            text,
            session: first.session.clone(),
            turn: first.turn.clone(),
            rect: rect?,
            anchor: a,
            head: b,
        })
    }
    pub fn drag_to(&mut self, point: Point<Pixels>) -> bool {
        if !self.dragging {
            return false;
        }
        let Some(anchor) = self.anchor.as_ref().and_then(|a| self.blocks.get(&a.block)) else {
            return false;
        };
        let mut candidates = self
            .blocks
            .iter()
            .filter(|(_, b)| b.session == anchor.session && b.turn == anchor.turn)
            .collect::<Vec<_>>();
        candidates.sort_by_key(|(_, b)| b.order);
        let hit = candidates
            .iter()
            .find(|(_, b)| b.layout.bounds().contains(&point))
            .or_else(|| {
                candidates.iter().min_by(|(_, a), (_, b)| {
                    let distance = |x: &Block| {
                        let rect = x.layout.bounds();
                        if point.y < rect.top() {
                            rect.top() - point.y
                        } else if point.y > rect.bottom() {
                            point.y - rect.bottom()
                        } else {
                            px(0.)
                        }
                    };
                    distance(a)
                        .partial_cmp(&distance(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            });
        let Some((key, block)) = hit else {
            return false;
        };
        let i = block
            .layout
            .index_for_position(point)
            .unwrap_or_else(|i| i)
            .min(block.text.len());
        self.head = Some(Position {
            block: (*key).clone(),
            index: boundary(&block.text, i),
        });
        true
    }
    pub fn select_all(&mut self) {
        let Some(block) = self.head.as_ref().and_then(|p| self.blocks.get(&p.block)) else {
            return;
        };
        let mut rows = self
            .blocks
            .iter()
            .filter(|(_, b)| b.session == block.session && b.turn == block.turn)
            .collect::<Vec<_>>();
        rows.sort_by_key(|(_, b)| b.order);
        if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
            self.anchor = Some(Position {
                block: first.0.clone(),
                index: 0,
            });
            self.head = Some(Position {
                block: last.0.clone(),
                index: last.1.text.len(),
            });
        }
    }
}
fn boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1
    }
    index
}
fn highlight(runs: Vec<TextRun>, ranges: &[Range<usize>], color: Hsla) -> Vec<TextRun> {
    if ranges.is_empty() {
        return runs;
    }
    let mut result = vec![];
    let mut offset = 0;
    for run in runs {
        let end = offset + run.len;
        let mut cuts = vec![offset, end];
        for range in ranges {
            for value in [range.start, range.end] {
                if value > offset && value < end {
                    cuts.push(value)
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for part in cuts.windows(2) {
            let mut piece = run.clone();
            piece.len = part[1] - part[0];
            if ranges.iter().any(|r| r.start < part[1] && r.end > part[0]) {
                piece.background_color = Some(color);
            }
            result.push(piece)
        }
        offset = end
    }
    result
}
/// `part` is stable inside one Markdown surface; scope.surface distinguishes timeline parts.
pub fn text(
    scope: &Scope,
    part: &str,
    content: String,
    runs: Vec<TextRun>,
    color: Hsla,
    links: Vec<(Range<usize>, String)>,
) -> AnyElement {
    let key = format!("{}:{}:{}:{part}", scope.session, scope.turn, scope.surface);
    let ranges = scope.state.borrow().ranges(&key);
    let text = StyledText::new(content.clone()).with_runs(highlight(runs, &ranges, color));
    let layout = text.layout().clone();
    let state = scope.state.clone();
    let (order, frame) = {
        let mut state = state.borrow_mut();
        let order = state.next_order;
        state.next_order += 1;
        (order, state.frame)
    };
    let install_state = state.clone();
    let install_key = key.clone();
    let block = Block {
        session: scope.session.clone(),
        turn: scope.turn.clone(),
        order,
        text: content.clone(),
        layout: layout.clone(),
        separator: scope.separator.into(),
        frame,
    };
    let changed = scope.changed.clone();
    let selected = scope.state.clone();
    let label = if links.is_empty() {
        text.into_any_element()
    } else {
        let ranges = links.iter().map(|(r, _)| r.clone()).collect();
        let urls = links.into_iter().map(|(_, u)| u).collect::<Vec<_>>();
        InteractiveText::new(
            ElementId::Name(format!("selection-links-{key}").into()),
            text,
        )
        .on_click(ranges, move |index, w, cx| {
            if selected.borrow().selected().is_some() {
                return;
            }
            if let Some(url) = urls.get(index) {
                w.dispatch_action(Box::new(crate::OpenLink { url: url.clone() }), cx)
            }
        })
        .into_any_element()
    };
    div()
        .id(ElementId::Name(format!("selectable-{key}").into()))
        .relative()
        .cursor(CursorStyle::IBeam)
        .child(label)
        .child(
            canvas(
                move |_, _, _| {
                    install_state.borrow_mut().blocks.insert(install_key, block);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_mouse_down(MouseButton::Left, move |event, w, cx| {
            let i = boundary(
                &content,
                layout
                    .index_for_position(event.position)
                    .unwrap_or_else(|i| i),
            );
            let mut s = state.borrow_mut();
            let p = Position {
                block: key.clone(),
                index: i,
            };
            if event.modifiers.shift && s.anchor.is_some() {
                s.head = Some(p)
            } else {
                s.anchor = Some(p.clone());
                s.head = Some(p)
            }
            if event.click_count >= 2 {
                let range = if event.click_count >= 3 {
                    0..content.len()
                } else {
                    use unicode_segmentation::UnicodeSegmentation;
                    content
                        .split_word_bound_indices()
                        .find(|(start, word)| *start <= i && i < start + word.len())
                        .map(|(start, word)| start..start + word.len())
                        .unwrap_or(i..i)
                };
                s.anchor = Some(Position {
                    block: key.clone(),
                    index: range.start,
                });
                s.head = Some(Position {
                    block: key.clone(),
                    index: range.end,
                });
            }
            s.dragging = true;
            drop(s);
            changed(w, cx);
            cx.stop_propagation();
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn utf8_selection_boundaries_never_split_chinese_or_emoji() {
        let text = "A中文🚀B";
        for i in 0..=text.len() {
            let b = boundary(text, i);
            assert!(text.is_char_boundary(b));
            assert!(b <= i);
        }
        assert_eq!(boundary(text, 8), 7);
    }
    #[::core::prelude::v1::test]
    fn highlight_preserves_mixed_font_runs_and_tracking() {
        let a = TextRun {
            len: 7,
            font: font(".AppleSystemUIFont"),
            color: rgb(0xffffff).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
            letter_spacing: px(-0.28),
        };
        let mut b = a.clone();
        b.len = 5;
        b.font.weight = FontWeight::SEMIBOLD;
        let selected = highlight(vec![a, b], &[4..9], rgb(0x3366ff).into());
        assert_eq!(selected.iter().map(|r| r.len).sum::<usize>(), 12);
        assert_eq!(
            selected
                .iter()
                .filter(|r| r.background_color.is_some())
                .map(|r| r.len)
                .sum::<usize>(),
            5
        );
        assert!(selected.iter().all(|r| r.letter_spacing == px(-0.28)));
        assert_eq!(selected.last().unwrap().font.weight, FontWeight::SEMIBOLD);
    }
}
