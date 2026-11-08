//! Selection belongs to the rendered native text layouts, not an invisible text copy.
use gpui::prelude::*;
use gpui::*;
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};
#[derive(Clone, PartialEq, serde::Deserialize, schemars::JsonSchema, Action)]
pub struct OpenLinkContext {
    pub url: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
}
#[derive(Clone)]
pub struct LinkContext {
    pub url: String,
    pub label: String,
    pub position: Point<Pixels>,
    pub selected: Option<usize>,
    pub typed: String,
    pub last_type: std::time::Instant,
}
#[derive(Clone)]
pub struct Scope {
    pub text_system: std::sync::Arc<TextSystem>,
    pub state: Rc<RefCell<TextSelection>>,
    pub session: String,
    pub turn: String,
    pub surface: String,
    pub annotation_surface: String,
    pub separator: &'static str,
    pub changed: Rc<dyn Fn(&mut Window, &mut App)>,
    pub open_link: Rc<dyn Fn(&str, &mut Window, &mut App)>,
}
#[derive(Clone)]
struct Block {
    session: String,
    turn: String,
    order: (usize, usize),
    annotation_surface: String,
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
    pub link_context: Option<LinkContext>,
    keyboard_extend_started: bool,
    pub pointer: Option<Point<Pixels>>,
    pub markers: HashMap<String, (Position, Position)>,
    frame: u64,
    turn_orders: HashMap<(String, String), usize>,
    next_order: HashMap<(String, String), usize>,
    ax_positions: HashMap<accesskit::NodeId, (String, Vec<usize>)>,
}
#[derive(Clone)]
pub struct Selected {
    pub text: String,
    pub session: String,
    pub turn: String,
    pub rect: Bounds<Pixels>,
    pub visible: bool,
    pub annotatable: bool,
    pub anchor: Position,
    pub head: Position,
}
impl TextSelection {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.next_order.clear();
        self.ax_positions.clear();
        let frame = self.frame;
        let mut retained = std::collections::HashSet::new();
        for p in self
            .anchor
            .iter()
            .chain(self.head.iter())
            .chain(self.markers.values().flat_map(|(a, b)| [a, b]))
        {
            if let Some(b) = self.blocks.get(&p.block) {
                retained.insert((b.session.clone(), b.turn.clone()));
            }
        }
        let selection_session = self
            .anchor
            .as_ref()
            .and_then(|p| self.blocks.get(&p.block))
            .map(|b| b.session.clone());
        self.blocks.retain(|_, b| {
            b.frame + 1 >= frame
                || retained.contains(&(b.session.clone(), b.turn.clone()))
                || selection_session.as_ref() == Some(&b.session)
        });
    }
    pub fn clear(&mut self) {
        self.anchor = None;
        self.head = None;
        self.dragging = false;
        self.pointer = None;
        self.keyboard_extend_started = false;
    }
    fn ordered(&self, a: &Position, b: &Position) -> Option<(Position, Position)> {
        let aa = self.blocks.get(&a.block)?;
        let bb = self.blocks.get(&b.block)?;
        if aa.session != bb.session {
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
        if block.session != first.session || block.order < first.order || block.order > last.order {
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
                v.session == first.session && v.order >= first.order && v.order <= last.order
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
            if block.frame + 1 < self.frame {
                continue;
            }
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
        let text = text;
        if text.is_empty() {
            return None;
        }
        let annotatable = first.turn == last.turn
            && first.annotation_surface == last.annotation_surface
            && !text.trim().is_empty();
        Some(Selected {
            text,
            session: first.session.clone(),
            turn: first.turn.clone(),
            visible: rect.is_some(),
            annotatable,
            rect: rect.unwrap_or_else(|| first.layout.bounds()),
            anchor: a,
            head: b,
        })
    }
    pub fn drag_to(&mut self, point: Point<Pixels>) -> bool {
        if !self.dragging {
            return false;
        }
        self.pointer = Some(point);
        let Some(anchor) = self.anchor.as_ref().and_then(|a| self.blocks.get(&a.block)) else {
            return false;
        };
        let mut candidates = self
            .blocks
            .iter()
            .filter(|(_, b)| b.frame == self.frame && b.session == anchor.session)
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
            .filter(|(_, b)| b.session == block.session)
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
impl TextSelection {
    pub fn set_turn_order(&mut self, session: &str, turns: &[String]) {
        self.turn_orders.retain(|(s, _), _| s != session);
        for (rank, turn) in turns.iter().enumerate() {
            self.turn_orders
                .insert((session.to_string(), turn.clone()), rank);
        }
        for block in self.blocks.values_mut().filter(|b| b.session == session) {
            if let Some(rank) = self
                .turn_orders
                .get(&(session.to_string(), block.turn.clone()))
            {
                block.order.0 = *rank;
            }
        }
    }
    pub fn capture_viewport_anchor(
        &self,
        session: &str,
        viewport: Bounds<Pixels>,
    ) -> Option<(String, String, Pixels)> {
        self.blocks
            .iter()
            .filter(|(_, b)| {
                b.session == session
                    && b.frame == self.frame
                    && !b.text.trim().is_empty()
                    && b.layout.bounds().bottom() > viewport.top()
                    && b.layout.bounds().top() < viewport.bottom()
            })
            .min_by_key(|(_, b)| b.order)
            .map(|(key, b)| {
                (
                    key.clone(),
                    b.text.clone(),
                    b.layout.bounds().top() - viewport.top(),
                )
            })
    }
    pub fn restore_viewport_anchor(
        &self,
        session: &str,
        key: &str,
        text: &str,
    ) -> Option<Bounds<Pixels>> {
        self.blocks
            .get(key)
            .filter(|b| b.session == session && b.frame == self.frame && b.text == text)
            .or_else(|| {
                self.blocks
                    .values()
                    .filter(|b| b.session == session && b.frame == self.frame && b.text == text)
                    .min_by_key(|b| b.order)
            })
            .map(|b| b.layout.bounds())
    }
    pub fn drag_session(&self) -> Option<&str> {
        self.anchor
            .as_ref()
            .and_then(|p| self.blocks.get(&p.block))
            .map(|b| b.session.as_str())
    }
    pub fn extend_key(&mut self, key: &str, word: bool) -> bool {
        if !self.keyboard_extend_started {
            if let (Some(a), Some(b)) = (&self.anchor, &self.head) {
                if let Some((start, end)) = self.ordered(a, b) {
                    if matches!(key, "left" | "up") {
                        self.anchor = Some(end);
                        self.head = Some(start)
                    } else if matches!(key, "right" | "down") {
                        self.anchor = Some(start);
                        self.head = Some(end)
                    }
                }
            }
            self.keyboard_extend_started = true;
        }
        let Some(head) = self.head.clone() else {
            return false;
        };
        let Some(block) = self.blocks.get(&head.block) else {
            return false;
        };
        let target = match key {
            "left" | "right" => {
                let direction = if key == "left" { -1 } else { 1 };
                let next = move_index(&block.text, head.index, direction, word);
                if next == head.index {
                    let next_block = self
                        .blocks
                        .iter()
                        .filter(|(_, b)| {
                            b.session == block.session
                                && if direction < 0 {
                                    b.order < block.order
                                } else {
                                    b.order > block.order
                                }
                        })
                        .min_by_key(|(_, b)| {
                            if direction < 0 {
                                (usize::MAX - b.order.0, usize::MAX - b.order.1)
                            } else {
                                b.order
                            }
                        });
                    next_block
                        .map(|(key, b)| Position {
                            block: key.clone(),
                            index: if direction < 0 { b.text.len() } else { 0 },
                        })
                        .unwrap_or(head.clone())
                } else {
                    Position {
                        block: head.block.clone(),
                        index: next,
                    }
                }
            }
            "up" | "down" => {
                let Some(origin) = block.layout.position_for_index(head.index) else {
                    return false;
                };
                let delta = if key == "up" {
                    -block.layout.line_height()
                } else {
                    block.layout.line_height()
                };
                let p = point(
                    origin.x,
                    origin.y + delta + block.layout.line_height() * 0.5,
                );
                let previous = self.dragging;
                self.dragging = true;
                let changed = self.drag_to(p);
                self.dragging = previous;
                self.pointer = None;
                return changed;
            }
            _ => return false,
        };
        self.head = Some(target);
        self.dragging = false;
        true
    }
}
fn move_index(text: &str, index: usize, direction: i32, word: bool) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let index = boundary(text, index);
    if word {
        let segments = text.split_word_bound_indices().collect::<Vec<_>>();
        if direction > 0 {
            segments
                .iter()
                .find(|(start, s)| start + s.len() > index && !s.trim().is_empty())
                .map(|(start, s)| start + s.len())
                .unwrap_or(text.len())
        } else {
            segments
                .iter()
                .rev()
                .find(|(start, s)| *start < index && !s.trim().is_empty())
                .map(|(start, _)| *start)
                .unwrap_or(0)
        }
    } else if direction > 0 {
        text.grapheme_indices(true)
            .find(|(i, _)| *i > index)
            .map(|(i, _)| i)
            .unwrap_or(text.len())
    } else {
        text.grapheme_indices(true)
            .rev()
            .find(|(i, _)| *i < index)
            .map(|(i, _)| i)
            .unwrap_or(0)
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
            if let Some(box_style) = &mut piece.inline_box {
                if part[0] != offset {
                    box_style.padding_left = px(0.);
                }
                if part[1] != end {
                    box_style.padding_right = px(0.);
                }
            }
            if ranges.iter().any(|r| r.start < part[1] && r.end > part[0]) {
                piece.background_color = Some(color);
            }
            result.push(piece)
        }
        offset = end
    }
    result
}
#[derive(Clone, Copy)]
pub enum TextSemantics {
    Paragraph,
    Heading(u8),
    ListItem,
    Blockquote,
    Cell,
    Code,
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
    text_semantic(
        scope,
        part,
        content,
        runs,
        color,
        links,
        TextSemantics::Paragraph,
    )
}
pub fn text_semantic(
    scope: &Scope,
    part: &str,
    content: String,
    runs: Vec<TextRun>,
    color: Hsla,
    links: Vec<(Range<usize>, String)>,
    semantics: TextSemantics,
) -> AnyElement {
    text_semantic_decorated(scope, part, content, runs, color, links, semantics, vec![])
}
/// Painted inline adornments reserve their advance in TextRun::inline_box;
/// they do not insert fake text into clipboard, selection, or accessibility.
pub enum InlineDecoration {
    Glyph {
        index: usize,
        offset: Point<Pixels>,
        size: Pixels,
        element: AnyElement,
    },
    DottedUnderline {
        range: Range<usize>,
        color: Hsla,
    },
}
pub fn decorate_text(
    label: AnyElement,
    layout: TextLayout,
    decorations: Vec<InlineDecoration>,
) -> Div {
    div().relative().child(label).child(
        canvas(
            move |_, w, cx| {
                let mut elements = vec![];
                let mut dots = vec![];
                for decoration in decorations {
                    match decoration {
                        InlineDecoration::Glyph {
                            index,
                            offset,
                            size: extent,
                            mut element,
                        } => {
                            let Some(origin) = layout.position_for_index(index).map(|p| p + offset)
                            else {
                                continue;
                            };
                            element.layout_as_root(
                                size(
                                    AvailableSpace::Definite(extent),
                                    AvailableSpace::Definite(extent),
                                ),
                                w,
                                cx,
                            );
                            element.prepaint_at(origin, w, cx);
                            elements.push(element);
                        }
                        InlineDecoration::DottedUnderline { range, color } => {
                            let text = layout.text();
                            let mut segments: Vec<(Pixels, Pixels, Pixels)> = vec![];
                            for (relative, ch) in text[range.clone()].char_indices() {
                                let index = range.start + relative;
                                let next = index + ch.len_utf8();
                                let Some(origin) = layout.position_for_index(index) else {
                                    continue;
                                };
                                let Some(line) = layout.line_layout_for_index(index) else {
                                    continue;
                                };
                                let local_start =
                                    text[..index].rfind('\n').map(|i| i + 1).unwrap_or(0);
                                let width = line.unwrapped_layout.x_for_index(next - local_start)
                                    - line.unwrapped_layout.x_for_index(index - local_start);
                                let y = origin.y
                                    + (layout.line_height() - line.ascent() - line.descent()) / 2.
                                    + line.ascent()
                                    + px(2.);
                                if let Some(last) = segments.last_mut().filter(|last| last.2 == y) {
                                    last.1 = origin.x + width;
                                } else {
                                    segments.push((origin.x, origin.x + width, y));
                                }
                            }
                            for (left, right, y) in segments {
                                let mut x = left;
                                while x < right {
                                    dots.push((
                                        Bounds::new(
                                            point(x, y),
                                            size(px(1.).min(right - x), px(1.)),
                                        ),
                                        color,
                                    ));
                                    x += px(2.);
                                }
                            }
                        }
                    }
                }
                (elements, dots)
            },
            |_, (mut elements, dots), w, cx| {
                for element in &mut elements {
                    element.paint(w, cx);
                }
                for (bounds, color) in dots {
                    let mut dot = fill(bounds, color);
                    dot.corner_radii = px(0.5).into();
                    w.paint_quad(dot);
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}
pub fn text_semantic_decorated(
    scope: &Scope,
    part: &str,
    content: String,
    runs: Vec<TextRun>,
    color: Hsla,
    links: Vec<(Range<usize>, String)>,
    semantics: TextSemantics,
    decorations: Vec<InlineDecoration>,
) -> AnyElement {
    text_semantic_with_wrap(scope, part, content, runs, color, links, semantics, decorations, true)
}
/// Source pre-wrap: preserve long unbroken tokens while retaining selection's
/// byte ranges, clipboard contents, inline styling and accessible text.
pub fn text_semantic_word_wrap(
    scope: &Scope, part: &str, content: String, runs: Vec<TextRun>, color: Hsla,
    links: Vec<(Range<usize>, String)>, semantics: TextSemantics,
) -> AnyElement {
    text_semantic_with_wrap(scope, part, content, runs, color, links, semantics, vec![], false)
}
fn text_semantic_with_wrap(
    scope: &Scope, part: &str, content: String, runs: Vec<TextRun>, color: Hsla,
    links: Vec<(Range<usize>, String)>, semantics: TextSemantics,
    decorations: Vec<InlineDecoration>, break_long_words: bool,
) -> AnyElement {
    let key = format!("{}:{}:{}:{part}", scope.session, scope.turn, scope.surface);
    let ax_scope = scope.clone();
    let ax_key = key.clone();
    let context_links = links.clone();
    let context_content = content.clone();
    let ax_links = links.clone();
    let ax_content = content.clone();
    let ranges = scope.state.borrow().ranges(&key);
    let text = StyledText::new(content.clone()).with_runs(highlight(runs, &ranges, color)).break_long_words(break_long_words);
    let layout = text.layout().clone();
    let context_layout = layout.clone();
    let ax_layout = layout.clone();
    let state = scope.state.clone();
    let frame = state.borrow().frame;
    let install_state = state.clone();
    let install_key = key.clone();
    let block = Block {
        session: scope.session.clone(),
        turn: scope.turn.clone(),
        annotation_surface: scope.annotation_surface.clone(),
        order: (0, 0),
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
        let open_link = scope.open_link.clone();
        InteractiveText::new(
            ElementId::Name(format!("selection-links-{key}").into()),
            text,
        )
        .on_click(ranges, move |index, w, cx| {
            if selected.borrow().selected().is_some() {
                return;
            }
            if let Some(url) = urls.get(index) {
                open_link(url, w, cx)
            }
        })
        .into_any_element()
    };
    div()
        .id(ElementId::Name(format!("selectable-{key}").into()))
        .relative()
        .cursor(CursorStyle::IBeam)
        .child(decorate_text(label, layout.clone(), decorations))
        .child(
            canvas(
                move |_, window, _| {
                    register_text_accessibility(
                        &ax_scope,
                        &ax_key,
                        &ax_content,
                        &ax_layout,
                        &ax_links,
                        semantics,
                        window,
                    );
                    let mut state = install_state.borrow_mut();
                    let mut block = block;
                    let turn_key = (block.session.clone(), block.turn.clone());
                    let rank = state.turn_orders.get(&turn_key).copied().unwrap_or(0);
                    let local = state.next_order.entry(turn_key).or_insert(0);
                    block.order = (rank, *local);
                    *local += 1;
                    state.blocks.insert(install_key, block);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_mouse_down(MouseButton::Right, move |event, w, cx| {
            let index = context_layout
                .index_for_position(event.position)
                .unwrap_or_else(|i| i);
            if let Some((range, url)) = context_links.iter().find(|(r, u)| {
                r.contains(&index) && (u.starts_with("https://") || u.starts_with("http://"))
            }) {
                w.dispatch_action(
                    Box::new(OpenLinkContext {
                        url: url.clone(),
                        label: context_content
                            .get(range.clone())
                            .unwrap_or("")
                            .trim()
                            .into(),
                        x: f32::from(event.position.x),
                        y: f32::from(event.position.y),
                    }),
                    cx,
                );
            }
            cx.stop_propagation();
        })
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
            s.pointer = Some(event.position);
            s.keyboard_extend_started = false;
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
            inline_box: None,
            font_size: None,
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

#[cfg(test)]
mod keyboard_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn native_selection_steps_unicode_graphemes_and_word_edges() {
        let text = "Alpha beta 中文 🚀 end";
        assert_eq!(move_index(text, 5, 1, false), 6);
        assert_eq!(move_index(text, 5, 1, true), 10);
        assert_eq!(move_index(text, 10, -1, true), 6);
        let rocket = text.find('🚀').unwrap();
        assert_eq!(move_index(text, rocket, 1, false), rocket + 4);
        assert_eq!(move_index(text, rocket + 4, -1, false), rocket);
        let combined = "a👩‍💻e\u{301}z";
        assert_eq!(move_index(combined, 1, 1, false), "a👩‍💻".len());
        assert_eq!(
            move_index(combined, "a👩‍💻".len(), 1, false),
            "a👩‍💻e\u{301}".len()
        );
    }
}

impl TextSelection {
    pub fn test_blocks(&self) -> serde_json::Value {
        let mut blocks = self
            .blocks
            .iter()
            .filter(|(_, b)| b.frame == self.frame)
            .collect::<Vec<_>>();
        blocks.sort_by_key(|(_, b)| b.order);
        serde_json::Value::Array(blocks.into_iter().map(|(key,b)|{let r=b.layout.bounds();serde_json::json!({"key":key,"session":b.session,"turn":b.turn,"text":b.text,"order":b.order,"rect":{"x":f32::from(r.left()),"y":f32::from(r.top()),"width":f32::from(r.size.width),"height":f32::from(r.size.height)},"points":b.text.char_indices().map(|(i,_)|i).chain(std::iter::once(b.text.len())).take(160).filter_map(|i|b.layout.position_for_index(i).map(|p|serde_json::json!({"byte":i,"x":f32::from(p.x),"y":f32::from(p.y)}))).collect::<Vec<_>>()})}).collect())
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    fn block(turn: &str, rank: usize, local: usize) -> Block {
        Block {
            session: "s".into(),
            turn: turn.into(),
            order: (rank, local),
            annotation_surface: "final".into(),
            text: "Paragraph".into(),
            layout: TextLayout::default(),
            separator: "\n\n".into(),
            frame: 1,
        }
    }
    #[::core::prelude::v1::test]
    fn offscreen_selected_turns_keep_document_order_when_history_is_prepended() {
        let mut state = TextSelection::default();
        state.frame = 1;
        state.blocks.insert("a".into(), block("first", 0, 0));
        state.blocks.insert("b".into(), block("second", 1, 0));
        state.anchor = Some(Position {
            block: "a".into(),
            index: 2,
        });
        state.head = Some(Position {
            block: "b".into(),
            index: 4,
        });
        for _ in 0..5 {
            state.begin_frame();
        }
        assert_eq!(state.blocks.len(), 2);
        state.set_turn_order("s", &["older".into(), "first".into(), "second".into()]);
        assert_eq!(state.blocks["a"].order, (1, 0));
        assert_eq!(state.blocks["b"].order, (2, 0));
        assert_eq!(state.ranges("a"), vec![2..9]);
        assert_eq!(state.ranges("b"), vec![0..4]);
        state.clear();
        state.begin_frame();
        assert!(state.blocks.is_empty());
    }
    #[::core::prelude::v1::test]
    fn partial_highlight_preserves_inline_box_advance() {
        let run = TextRun {
            inline_box: Some(InlineTextBox {
                baseline_offset: px(0.),
                padding_left: px(3.25),
                padding_right: px(3.25),
                background_height: px(17.),
                corner_radius: px(3.),
            }),
            font_size: Some(px(13.)),
            len: 10,
            font: font("Menlo"),
            letter_spacing: px(-0.28),
            color: rgb(0).into(),
            background_color: Some(rgb(0).into()),
            underline: None,
            strikethrough: None,
        };
        let parts = highlight(vec![run], &[2..8], rgb(0xffffff).into());
        assert_eq!(parts.iter().map(|r| r.len).sum::<usize>(), 10);
        assert_eq!(
            parts
                .iter()
                .map(|r| f32::from(
                    r.inline_box.unwrap().padding_left + r.inline_box.unwrap().padding_right
                ))
                .sum::<f32>(),
            6.5
        );
        assert_eq!(parts[1].inline_box.unwrap().padding_left, px(0.));
        assert_eq!(parts[1].inline_box.unwrap().padding_right, px(0.));
    }
}
fn register_text_accessibility(
    scope: &Scope,
    key: &str,
    content: &str,
    layout: &TextLayout,
    links: &[(Range<usize>, String)],
    semantics: TextSemantics,
    window: &Window,
) {
    use accesskit::{Action, Node, Role, TextPosition};
    use unicode_segmentation::UnicodeSegmentation;
    let bounds = layout.bounds();
    let clip = bounds.intersect(&window.content_mask().bounds);
    if content.is_empty() || clip.size.width <= px(0.) || clip.size.height <= px(0.) {
        return;
    }
    let ax_key = format!("transcript:{key}");
    let mut cuts = vec![0, content.len()];
    for (r, _) in links {
        cuts.push(boundary(content, r.start));
        cuts.push(boundary(content, r.end));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut children = vec![];
    let handler = text_accessibility_handler(scope);
    for (part, range) in cuts.windows(2).enumerate() {
        let start = range[0];
        let end = range[1];
        if start == end {
            continue;
        }
        let link = links
            .iter()
            .find(|(r, _)| r.start <= start && end <= r.end)
            .map(|(_, u)| u.clone());
        let segment_key = format!("{ax_key}:segment:{part}");
        let Some(segment_id) = crate::accessibility::node_id(&segment_key, window) else {
            return;
        };
        let mut node = Node::new(Role::Label);
        let mut run_positions = vec![];
        node.set_value(&content[start..end]);
        node.set_read_only();
        let mut run_ids = vec![];
        let mut segment_bounds = None::<Bounds<Pixels>>;
        let mut boundaries = vec![start];
        for (i, g) in content[start..end].grapheme_indices(true) {
            if g.len() <= u8::MAX as usize {
                boundaries.push(start + i + g.len())
            } else {
                for (j, c) in g.char_indices() {
                    boundaries.push(start + i + j + c.len_utf8())
                }
            }
        }
        let mut line_start = 0;
        while line_start + 1 < boundaries.len() {
            let begin = layout
                .position_for_index(boundaries[line_start])
                .unwrap_or(bounds.origin);
            let mut line_end = line_start + 1;
            while line_end + 1 < boundaries.len() {
                let pos = layout
                    .position_for_index(boundaries[line_end])
                    .unwrap_or(begin);
                if pos.y != begin.y {
                    break;
                }
                line_end += 1
            }
            let bytes = boundaries[line_start]..boundaries[line_end];
            let mut end_pos = layout
                .position_for_index(bytes.end)
                .unwrap_or(point(bounds.right(), begin.y));
            if end_pos.y != begin.y {
                end_pos.x = bounds.right()
            }
            let run_bounds = Bounds::new(
                begin,
                size((end_pos.x - begin.x).max(px(1.)), layout.line_height()),
            );
            segment_bounds = Some(segment_bounds.map_or(run_bounds, |b| b.union(&run_bounds)));
            let run_key = format!("{segment_key}:line:{line_start}");
            let Some(run_id) = crate::accessibility::node_id(&run_key, window) else {
                return;
            };
            run_ids.push(run_id);
            let mut run = Node::new(Role::TextRun);
            run.set_value(&content[bytes.clone()]);
            run.set_bounds(crate::accessibility::rect(run_bounds));
            let indices = boundaries[line_start..=line_end].to_vec();
            run.set_character_lengths(
                indices
                    .windows(2)
                    .map(|b| (b[1] - b[0]) as u8)
                    .collect::<Vec<_>>(),
            );
            let positions = indices[..indices.len() - 1]
                .iter()
                .map(|i| {
                    layout
                        .position_for_index(*i)
                        .map_or(0., |p| f32::from(p.x - begin.x))
                })
                .collect::<Vec<_>>();
            let widths = indices
                .windows(2)
                .enumerate()
                .map(|(n, r)| {
                    let e = layout.position_for_index(r[1]).unwrap_or(end_pos);
                    if e.y == begin.y {
                        (f32::from(e.x - begin.x) - positions[n]).max(0.)
                    } else {
                        (f32::from(end_pos.x - begin.x) - positions[n]).max(0.)
                    }
                })
                .collect::<Vec<_>>();
            run.set_character_positions(positions);
            run.set_character_widths(widths);
            run.set_text_direction(accesskit::TextDirection::LeftToRight);
            let words = content[bytes.clone()]
                .unicode_word_indices()
                .map(|(at, _)| indices.partition_point(|i| *i < bytes.start + at) as u8)
                .collect::<Vec<_>>();
            if indices.len() < 256 {
                run.set_word_starts(words)
            }
            scope
                .state
                .borrow_mut()
                .ax_positions
                .insert(run_id, (key.into(), indices.clone()));
            run_positions.push((run_id, indices));
            crate::accessibility::register(run_key, run, false, None, window);
            line_start = line_end;
        }
        node.set_children(run_ids);
        node.set_bounds(crate::accessibility::rect(segment_bounds.unwrap_or(bounds)));
        node.add_action(Action::SetTextSelection);
        let position = |byte: usize| {
            run_positions.iter().find_map(|(id, indices)| {
                (indices[0] <= byte && byte <= *indices.last().unwrap()).then(|| TextPosition {
                    node: *id,
                    character_index: indices.partition_point(|i| *i < byte),
                })
            })
        };
        if let Some(r) = scope
            .state
            .borrow()
            .ranges(key)
            .first()
            .filter(|r| r.start < end && r.end > start)
        {
            if let (Some(anchor), Some(focus)) =
                (position(r.start.max(start)), position(r.end.min(end)))
            {
                node.set_text_selection(accesskit::TextSelection { anchor, focus });
            }
        }
        if let Some(url) = link {
            let link_key = format!("{segment_key}:link");
            let Some(id) = crate::accessibility::node_id(&link_key, window) else {
                return;
            };
            children.push(id);
            let mut link = Node::new(Role::Link);
            link.set_label(&content[start..end]);
            link.set_url(url.clone());
            link.set_bounds(crate::accessibility::rect(segment_bounds.unwrap_or(bounds)));
            link.set_children([segment_id]);
            link.add_action(Action::Click);
            let open = scope.open_link.clone();
            let click: crate::accessibility::Handler = std::rc::Rc::new(move |request, w, cx| {
                if request.action == Action::Click {
                    open(&url, w, cx)
                }
            });
            crate::accessibility::register(link_key, link, false, Some(click), window);
        } else {
            children.push(segment_id)
        }
        crate::accessibility::register(segment_key, node, false, Some(handler.clone()), window);
    }
    let mut paragraph = Node::new(match semantics {
        TextSemantics::Paragraph => Role::Paragraph,
        TextSemantics::Heading(_) => Role::Heading,
        TextSemantics::ListItem => Role::ListItem,
        TextSemantics::Blockquote => Role::Blockquote,
        TextSemantics::Cell => Role::Cell,
        TextSemantics::Code => Role::Code,
    });
    if let TextSemantics::Heading(level) = semantics {
        paragraph.set_level(level as usize)
    }
    paragraph.set_bounds(crate::accessibility::rect(bounds));
    paragraph.set_children(children);
    paragraph.set_read_only();
    crate::accessibility::register(ax_key, paragraph, false, None, window);
}

fn text_accessibility_handler(scope: &Scope) -> crate::accessibility::Handler {
    use accesskit::{Action, ActionData, TextPosition};
    let state = scope.state.clone();
    let changed = scope.changed.clone();
    let session = scope.session.clone();
    let handler: crate::accessibility::Handler = std::rc::Rc::new(move |request, w, cx| {
        if request.action != Action::SetTextSelection {
            return;
        }
        let Some(ActionData::SetTextSelection(selection)) = request.data else {
            return;
        };
        let mut state = state.borrow_mut();
        let resolve = |p: TextPosition| {
            state.ax_positions.get(&p.node).and_then(|(key, b)| {
                let block = state.blocks.get(key)?;
                if block.session != session {
                    return None;
                }
                Some(Position {
                    block: key.clone(),
                    index: b
                        .get(p.character_index)
                        .copied()
                        .unwrap_or(block.text.len()),
                })
            })
        };
        let (Some(anchor), Some(head)) = (resolve(selection.anchor), resolve(selection.focus))
        else {
            return;
        };
        state.anchor = Some(anchor);
        state.head = Some(head);
        state.dragging = false;
        state.keyboard_extend_started = true;
        drop(state);
        changed(w, cx);
    });

    handler
}
