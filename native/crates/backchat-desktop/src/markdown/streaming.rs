//! Native port of streaming-markdown 0.2.15's incremental parser.
//! MIT, Copyright 2024 Damian Tarnawski. See licenses/streaming-markdown-MIT.txt.
//! Keep this state machine separate from the settled Streamdown/remend pipeline.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
const DOCUMENT: u32 = 1;
const PARAGRAPH: u32 = 2;
const HEADING_1: u32 = 3;
const HEADING_6: u32 = 8;
const CODE_BLOCK: u32 = 9;
const CODE_FENCE: u32 = 10;
const CODE_INLINE: u32 = 11;
const ITALIC_AST: u32 = 12;
const ITALIC_UND: u32 = 13;
const STRONG_AST: u32 = 14;
const STRONG_UND: u32 = 15;
const STRIKE: u32 = 16;
const LINK: u32 = 17;
const RAW_URL: u32 = 18;
const IMAGE: u32 = 19;
const BLOCKQUOTE: u32 = 20;
const LINE_BREAK: u32 = 21;
const RULE: u32 = 22;
const LIST_UNORDERED: u32 = 23;
const LIST_ORDERED: u32 = 24;
const LIST_ITEM: u32 = 25;
const CHECKBOX: u32 = 26;
const TABLE: u32 = 27;
const TABLE_ROW: u32 = 28;
const TABLE_CELL: u32 = 29;
const EQUATION_BLOCK: u32 = 30;
const EQUATION_INLINE: u32 = 31;
const NEWLINE: u32 = 101;
const MAYBE_URL: u32 = 102;
const MAYBE_TASK: u32 = 103;
const MAYBE_BR: u32 = 104;
const MAYBE_EQ_BLOCK: u32 = 105;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Node {
    pub token: u32,
    pub attrs: BTreeMap<String, String>,
    pub children: Vec<Child>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub(super) enum Child {
    Text(String),
    Node(Node),
}
#[derive(Clone)]
pub(super) struct Parser {
    pub pending: String,
    text: String,
    tokens: Vec<u32>,
    token: u32,
    spaces: Vec<i32>,
    indent: String,
    indent_len: i32,
    fence_start: usize,
    fence_end: usize,
    blockquote_idx: usize,
    hr_char: String,
    hr_chars: usize,
    table_state: usize,
    nodes: Vec<Node>,
    stack: Vec<usize>,
    parents: Vec<usize>,
}
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}
fn at(s: &str, i: usize) -> char {
    s.encode_utf16()
        .nth(i)
        .map(|x| char::from_u32(x as u32).unwrap_or('\u{fffd}'))
        .unwrap_or('\0')
}
fn slice(s: &str, start: usize, end: Option<usize>) -> String {
    String::from_utf16_lossy(
        &s.encode_utf16()
            .skip(start)
            .take(end.unwrap_or(usize::MAX).saturating_sub(start))
            .collect::<Vec<_>>(),
    )
}
fn digit(c: char) -> bool {
    c.is_ascii_digit()
}
fn delimiter(c: char) -> bool {
    matches!(
        c,
        ' ' | ':' | ';' | ')' | ',' | '!' | '.' | '?' | ']' | '\n'
    )
}
impl Default for Parser {
    fn default() -> Self {
        Self {
            pending: String::new(),
            text: String::new(),
            tokens: vec![DOCUMENT],
            token: DOCUMENT,
            spaces: vec![0],
            indent: String::new(),
            indent_len: 0,
            fence_start: 0,
            fence_end: 0,
            blockquote_idx: 0,
            hr_char: String::new(),
            hr_chars: 0,
            table_state: 0,
            nodes: vec![Node {
                token: DOCUMENT,
                attrs: BTreeMap::new(),
                children: vec![],
            }],
            stack: vec![0],
            parents: vec![0],
        }
    }
}
impl Parser {
    fn len(&self) -> usize {
        self.tokens.len() - 1
    }
    fn render_add(&mut self, token: u32) {
        let id = self.nodes.len();
        self.parents.push(*self.stack.last().unwrap());
        self.nodes.push(Node {
            token,
            attrs: BTreeMap::new(),
            children: vec![],
        });
        self.stack.push(id);
    }
    fn render_end(&mut self) {
        if self.stack.len() > 1 {
            let id = self.stack.pop().unwrap();
            let parent = self.parents[id];
            let node = self.nodes[id].clone();
            self.nodes[parent].children.push(Child::Node(node));
        }
    }
    fn set_attr(&mut self, name: &str, value: String) {
        let id = *self.stack.last().unwrap();
        self.nodes[id].attrs.insert(name.into(), value);
    }
    fn render_text(&mut self, text: String) {
        let node = &mut self.nodes[*self.stack.last().unwrap()];
        if let Some(Child::Text(t)) = node.children.last_mut() {
            t.push_str(&text)
        } else if !text.is_empty() {
            node.children.push(Child::Text(text))
        }
    }
    fn flush(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.render_text(text)
        }
    }
    fn end_token(&mut self) {
        if self.tokens.len() > 1 {
            self.tokens.pop();
            self.token = *self.tokens.last().unwrap();
            self.render_end();
        }
    }
    fn add_token(&mut self, token: u32) {
        if matches!(*self.tokens.last().unwrap(), LIST_ORDERED | LIST_UNORDERED)
            && token != LIST_ITEM
        {
            self.end_token()
        };
        self.tokens.push(token);
        if self.spaces.len() < self.tokens.len() {
            self.spaces.resize(self.tokens.len(), 0)
        }
        self.token = token;
        self.render_add(token);
    }
    fn end_to(&mut self, len: usize) {
        self.fence_start = 0;
        while self.len() > len {
            self.end_token()
        }
    }
    fn end_indent(&mut self, mut indent: i32) -> i32 {
        let mut idx = 0;
        for i in 0..=self.len() {
            indent -= self.spaces[i];
            if indent < 0 {
                break;
            }
            if matches!(
                self.tokens[i],
                CODE_BLOCK | CODE_FENCE | BLOCKQUOTE | LIST_ITEM
            ) {
                idx = i
            }
        }
        while self.len() > idx {
            self.end_token()
        }
        indent
    }
    fn continue_list(&mut self, token: u32) -> bool {
        let (mut list, mut item) = (None, None);
        for i in self.blockquote_idx + 1..=self.len() {
            if self.tokens[i] == LIST_ITEM {
                if self.indent_len < self.spaces[i] {
                    item = None;
                    break;
                }
                item = Some(i)
            } else if self.tokens[i] == token {
                list = Some(i)
            }
        }
        if let Some(item) = item {
            self.end_to(item);
            self.add_token(token);
            true
        } else if let Some(list) = list {
            self.end_to(list);
            false
        } else {
            self.end_to(self.blockquote_idx);
            self.add_token(token);
            true
        }
    }
    fn clear_root(&mut self) {
        self.indent.clear();
        self.indent_len = 0;
        self.pending.clear()
    }
    fn add_item(&mut self, prefix: usize) {
        self.add_token(LIST_ITEM);
        let len = self.len();
        self.spaces[len] = self.indent_len + prefix as i32;
        self.clear_root();
        self.token = MAYBE_TASK;
    }
    pub fn write(&mut self, chunk: &str) {
        for c in chunk.chars() {
            let ch = c.to_string();
            if self.token == NEWLINE {
                match c {
                    ' ' => {
                        self.indent_len += 1;
                        continue;
                    }
                    '\t' => {
                        self.indent_len += 4;
                        continue;
                    }
                    _ => {}
                }
                let indent = self.end_indent(self.indent_len);
                self.indent_len = 0;
                self.token = *self.tokens.last().unwrap();
                if indent > 0 {
                    self.write(&" ".repeat(indent as usize))
                }
            }
            let pending = format!("{}{c}", self.pending);
            match self.token {
                LINE_BREAK | DOCUMENT | BLOCKQUOTE | LIST_ORDERED | LIST_UNORDERED => {
                    match at(&self.pending, 0) {
                        '\0' => {
                            self.pending = ch;
                            continue;
                        }
                        ' ' => {
                            self.pending = ch;
                            self.indent.push(' ');
                            self.indent_len += 1;
                            continue;
                        }
                        '\t' => {
                            self.pending = ch;
                            self.indent.push('\t');
                            self.indent_len += 4;
                            continue;
                        }
                        '\n' => {
                            if *self.tokens.last().unwrap() == LIST_ITEM && self.token == LINE_BREAK
                            {
                                self.end_token();
                                self.clear_root();
                                self.pending = ch;
                                continue;
                            }
                            self.end_to(self.blockquote_idx);
                            self.clear_root();
                            self.blockquote_idx = 0;
                            self.fence_start = 0;
                            self.pending = ch;
                            continue;
                        }
                        '#' => {
                            if c == '#' && js_len(&self.pending) < 6 {
                                self.pending = pending;
                                continue;
                            }
                            if c == ' ' {
                                self.end_indent(self.indent_len);
                                self.add_token(
                                    HEADING_1 + (js_len(&self.pending).min(6) - 1) as u32,
                                );
                                self.clear_root();
                                continue;
                            }
                        }
                        '>' => {
                            if let Some(idx) = (self.blockquote_idx + 1..=self.len())
                                .find(|&i| self.tokens[i] == BLOCKQUOTE)
                            {
                                self.blockquote_idx = idx
                            } else {
                                self.end_to(self.blockquote_idx);
                                self.blockquote_idx += 1;
                                self.fence_start = 0;
                                self.add_token(BLOCKQUOTE)
                            }
                            self.clear_root();
                            self.pending = ch;
                            continue;
                        }
                        '-' | '*' | '_' => {
                            if self.hr_chars == 0 {
                                self.hr_chars = 1;
                                self.hr_char = self.pending.clone()
                            }
                            if self.hr_chars > 0 {
                                if ch == self.hr_char {
                                    self.hr_chars += 1;
                                    self.pending = pending;
                                    continue;
                                }
                                if c == ' ' {
                                    self.pending = pending;
                                    continue;
                                }
                                if c == '\n' && self.hr_chars >= 3 {
                                    self.end_indent(self.indent_len);
                                    self.render_add(RULE);
                                    self.render_end();
                                    self.clear_root();
                                    self.hr_chars = 0;
                                    continue;
                                }
                                self.hr_chars = 0
                            }
                            if at(&self.pending, 0) != '_' && at(&self.pending, 1) == ' ' {
                                self.continue_list(LIST_UNORDERED);
                                self.add_item(2);
                                self.write(&slice(&pending, 2, None));
                                continue;
                            }
                        }
                        '`' => {
                            if js_len(&self.pending) < 3 {
                                if c == '`' {
                                    self.pending = pending;
                                    self.fence_start = js_len(&self.pending);
                                    continue;
                                }
                                self.fence_start = 0
                            } else {
                                match c {
                                    '`' => {
                                        if js_len(&self.pending) == self.fence_start {
                                            self.pending = pending;
                                            self.fence_start = js_len(&self.pending)
                                        } else {
                                            self.add_token(PARAGRAPH);
                                            self.clear_root();
                                            self.fence_start = 0;
                                            self.write(&pending)
                                        }
                                        continue;
                                    }
                                    '\n' => {
                                        self.end_indent(self.indent_len);
                                        self.add_token(CODE_FENCE);
                                        if js_len(&self.pending) > self.fence_start {
                                            self.set_attr(
                                                "class",
                                                slice(&self.pending, self.fence_start, None),
                                            )
                                        }
                                        self.clear_root();
                                        self.token = NEWLINE;
                                        continue;
                                    }
                                    _ => {
                                        self.pending = pending;
                                        continue;
                                    }
                                }
                            }
                        }
                        '+' => {
                            if c == ' ' {
                                self.continue_list(LIST_UNORDERED);
                                self.add_item(2);
                                continue;
                            }
                        }
                        '0'..='9' => {
                            if self.pending.ends_with('.') {
                                if c == ' ' {
                                    if self.continue_list(LIST_ORDERED) && self.pending != "1." {
                                        self.set_attr(
                                            "start",
                                            slice(
                                                &self.pending,
                                                0,
                                                Some(js_len(&self.pending) - 1),
                                            ),
                                        )
                                    }
                                    self.add_item(js_len(&self.pending) + 1);
                                    continue;
                                }
                            } else if c == '.' || digit(c) {
                                self.pending = pending;
                                continue;
                            }
                        }
                        '|' => {
                            self.end_to(self.blockquote_idx);
                            self.add_token(TABLE);
                            self.add_token(TABLE_ROW);
                            self.pending.clear();
                            self.write(&ch);
                            continue;
                        }
                        _ => {}
                    }
                    let mut to_write = pending;
                    if self.token == LINE_BREAK {
                        self.token = *self.tokens.last().unwrap();
                        self.render_add(LINE_BREAK);
                        self.render_end()
                    } else if self.indent_len >= 4 {
                        let mut start = 0;
                        while start < 4 {
                            if at(&self.indent, start) == '\t' {
                                start += 1;
                                break;
                            }
                            start += 1
                        }
                        to_write = slice(&self.indent, start, None) + &to_write;
                        self.add_token(CODE_BLOCK)
                    } else {
                        self.add_token(PARAGRAPH)
                    }
                    self.clear_root();
                    self.write(&to_write);
                    continue;
                }
                TABLE => {
                    if self.table_state == 1 {
                        match c {
                            '-' | ' ' | '|' | ':' => {
                                self.pending = pending;
                                continue;
                            }
                            '\n' => {
                                self.table_state = 2;
                                self.pending.clear();
                                continue;
                            }
                            _ => {
                                self.end_token();
                                self.table_state = 0
                            }
                        }
                    } else {
                        match self.pending.as_str() {
                            "|" => {
                                self.add_token(TABLE_ROW);
                                self.pending.clear();
                                self.write(&ch);
                                continue;
                            }
                            "\n" => {
                                self.end_token();
                                self.pending.clear();
                                self.table_state = 0;
                                self.write(&ch);
                                continue;
                            }
                            _ => {}
                        }
                    }
                }
                TABLE_ROW => match self.pending.as_str() {
                    "" => {}
                    "|" => {
                        self.add_token(TABLE_CELL);
                        self.end_token();
                        self.pending.clear();
                        self.write(&ch);
                        continue;
                    }
                    "\n" => {
                        self.end_token();
                        self.table_state = (self.table_state + 1).min(2);
                        self.pending.clear();
                        self.write(&ch);
                        continue;
                    }
                    _ => {
                        self.add_token(TABLE_CELL);
                        self.write(&ch);
                        continue;
                    }
                },
                TABLE_CELL => {
                    if self.pending == "|" {
                        self.flush();
                        self.end_token();
                        self.pending.clear();
                        self.write(&ch);
                        continue;
                    }
                }
                CODE_BLOCK => match pending.as_str() {
                    "\n    " | "\n   \t" | "\n  \t" | "\n \t" | "\n\t" => {
                        self.text.push('\n');
                        self.pending.clear();
                        continue;
                    }
                    "\n" | "\n " | "\n  " | "\n   " => {
                        self.pending = pending;
                        continue;
                    }
                    _ => {
                        if !self.pending.is_empty() {
                            self.flush();
                            self.end_token();
                            self.pending = ch
                        } else {
                            self.text.push(c)
                        }
                        continue;
                    }
                },
                CODE_FENCE => {
                    match c {
                        '`' => {
                            self.pending = pending;
                            continue;
                        }
                        '\n' => {
                            if js_len(&pending) == self.fence_start + self.fence_end + 1 {
                                self.flush();
                                self.end_token();
                                self.pending.clear();
                                self.fence_start = 0;
                                self.fence_end = 0;
                                self.token = NEWLINE;
                                continue;
                            }
                            self.token = NEWLINE
                        }
                        ' ' => {
                            if self.pending.starts_with('\n') {
                                self.pending = pending;
                                self.fence_end += 1;
                                continue;
                            }
                        }
                        _ => {}
                    }
                    self.text.push_str(&self.pending);
                    self.pending = ch;
                    self.fence_end = 1;
                    continue;
                }
                CODE_INLINE => match c {
                    '`' => {
                        if js_len(&pending)
                            == self.fence_start + usize::from(self.pending.starts_with(' '))
                        {
                            self.flush();
                            self.end_token();
                            self.pending.clear();
                            self.fence_start = 0
                        } else {
                            self.pending = pending
                        }
                        continue;
                    }
                    '\n' => {
                        self.text.push_str(&self.pending);
                        self.pending.clear();
                        self.token = LINE_BREAK;
                        self.blockquote_idx = 0;
                        self.flush();
                        continue;
                    }
                    ' ' => {
                        self.text.push_str(&self.pending);
                        self.pending = ch;
                        continue;
                    }
                    _ => {
                        self.text.push_str(&pending);
                        self.pending.clear();
                        continue;
                    }
                },
                MAYBE_TASK => {
                    let len = js_len(&self.pending);
                    if (len == 0 && c == '[')
                        || (len == 1 && matches!(c, ' ' | 'x'))
                        || (len == 2 && c == ']')
                    {
                        self.pending = pending;
                        continue;
                    }
                    if len == 3 && c == ' ' {
                        self.render_add(CHECKBOX);
                        if at(&self.pending, 1) == 'x' {
                            self.set_attr("checked", String::new())
                        }
                        self.render_end();
                        self.pending = " ".into();
                        continue;
                    }
                    self.token = *self.tokens.last().unwrap();
                    self.pending.clear();
                    self.write(&pending);
                    continue;
                }
                STRONG_AST | STRONG_UND => {
                    let (symbol, italic) = if self.token == STRONG_UND {
                        ('_', ITALIC_UND)
                    } else {
                        ('*', ITALIC_AST)
                    };
                    if self.pending == symbol.to_string() {
                        self.flush();
                        if c == symbol {
                            self.end_token();
                            self.pending.clear();
                            continue;
                        }
                        self.add_token(italic);
                        self.pending = ch;
                        continue;
                    }
                }
                ITALIC_AST | ITALIC_UND => {
                    let (symbol, strong) = if self.token == ITALIC_UND {
                        ('_', STRONG_UND)
                    } else {
                        ('*', STRONG_AST)
                    };
                    if self.pending == symbol.to_string() {
                        if c == symbol {
                            if self.tokens[self.len().saturating_sub(1)] == strong {
                                self.pending = pending
                            } else {
                                self.flush();
                                self.add_token(strong);
                                self.pending.clear()
                            }
                        } else {
                            self.flush();
                            self.end_token();
                            self.pending = ch
                        }
                        continue;
                    }
                    if self.pending == symbol.to_string().repeat(2) {
                        let italic = self.token;
                        self.flush();
                        self.end_token();
                        self.end_token();
                        if c != symbol {
                            self.add_token(italic);
                            self.pending = ch
                        } else {
                            self.pending.clear()
                        }
                        continue;
                    }
                }
                STRIKE => {
                    if pending == "~~" {
                        self.flush();
                        self.end_token();
                        self.pending.clear();
                        continue;
                    }
                }
                MAYBE_EQ_BLOCK => {
                    if c == '\n' {
                        self.flush();
                        self.add_token(EQUATION_BLOCK);
                        self.pending.clear()
                    } else {
                        self.token = *self.tokens.last().unwrap();
                        self.text.push_str(if self.pending.starts_with('\\') {
                            "["
                        } else {
                            "$$"
                        });
                        self.pending.clear();
                        self.write(&ch)
                    }
                    continue;
                }
                EQUATION_BLOCK => {
                    if pending == "\\]" || pending == "$$" {
                        self.flush();
                        self.end_token();
                        self.pending.clear();
                        continue;
                    }
                }
                EQUATION_INLINE => {
                    if pending == "\\)" || self.pending.starts_with('$') {
                        self.flush();
                        self.end_token();
                        if c == ')' {
                            self.pending.clear()
                        } else {
                            self.pending = ch
                        }
                        continue;
                    }
                }
                MAYBE_URL => {
                    if matches!(pending.as_str(), "http://" | "https://") {
                        self.flush();
                        self.add_token(RAW_URL);
                        self.pending = pending.clone();
                        self.text = pending
                    } else if at("http:/", js_len(&self.pending)) == c
                        || at("https:/", js_len(&self.pending)) == c
                    {
                        self.pending = pending
                    } else {
                        self.token = *self.tokens.last().unwrap();
                        self.write(&ch)
                    }
                    continue;
                }
                LINK | IMAGE => {
                    if self.pending == "]" {
                        self.flush();
                        if c == '(' {
                            self.pending = pending
                        } else {
                            self.end_token();
                            self.pending = ch
                        }
                        continue;
                    }
                    if self.pending.starts_with("](") {
                        if c == ')' {
                            self.set_attr(
                                if self.token == LINK { "href" } else { "src" },
                                slice(&self.pending, 2, None),
                            );
                            self.end_token();
                            self.pending.clear()
                        } else {
                            self.pending.push(c)
                        }
                        continue;
                    }
                }
                RAW_URL => {
                    if matches!(c, ' ' | '\n' | '\\') {
                        self.set_attr("href", self.pending.clone());
                        self.flush();
                        self.end_token();
                        self.pending = ch
                    } else {
                        self.text.push(c);
                        self.pending = pending
                    }
                    continue;
                }
                MAYBE_BR => {
                    if pending.starts_with("<br") {
                        if js_len(&pending) == 3
                            || c == ' '
                            || (c == '/' && (js_len(&pending) == 4 || self.pending.ends_with(' ')))
                        {
                            self.pending = pending;
                            continue;
                        }
                        if c == '>' {
                            self.flush();
                            self.token = *self.tokens.last().unwrap();
                            self.render_add(LINE_BREAK);
                            self.render_end();
                            self.pending.clear();
                            continue;
                        }
                    }
                    self.token = *self.tokens.last().unwrap();
                    self.text.push('<');
                    self.pending = slice(&self.pending, 1, None);
                    self.write(&ch);
                    continue;
                }
                _ => {}
            }
            match at(&self.pending, 0) {
                '\\' => {
                    if !matches!(self.token, IMAGE | EQUATION_BLOCK | EQUATION_INLINE) {
                        match c {
                            '(' => {
                                self.flush();
                                self.add_token(EQUATION_INLINE);
                                self.pending.clear();
                                continue;
                            }
                            '[' => {
                                self.token = MAYBE_EQ_BLOCK;
                                self.pending = pending;
                                continue;
                            }
                            '\n' => {
                                self.pending = ch;
                                continue;
                            }
                            _ => {
                                self.pending.clear();
                                self.text.push_str(if c.is_ascii_alphanumeric() {
                                    &pending
                                } else {
                                    &ch
                                });
                                continue;
                            }
                        }
                    }
                }
                '\n' => {
                    if !matches!(self.token, IMAGE | EQUATION_BLOCK | EQUATION_INLINE) {
                        self.flush();
                        if (HEADING_1..=HEADING_6).contains(&self.token) {
                            self.end_to(self.blockquote_idx)
                        } else {
                            self.token = LINE_BREAK
                        }
                        self.blockquote_idx = 0;
                        self.pending = ch;
                        continue;
                    }
                }
                '<' => {
                    if !matches!(self.token, IMAGE | EQUATION_BLOCK | EQUATION_INLINE) {
                        self.flush();
                        self.pending = pending;
                        self.token = MAYBE_BR;
                        continue;
                    }
                }
                '`' => {
                    if self.token != IMAGE {
                        if c == '`' {
                            self.fence_start += 1;
                            self.pending = pending
                        } else {
                            self.fence_start += 1;
                            self.flush();
                            self.add_token(CODE_INLINE);
                            self.text = if matches!(c, ' ' | '\n') {
                                String::new()
                            } else {
                                ch
                            };
                            self.pending.clear()
                        }
                        continue;
                    }
                }
                '_' | '*' => {
                    if !matches!(
                        self.token,
                        IMAGE | EQUATION_BLOCK | EQUATION_INLINE | STRONG_AST
                    ) {
                        let symbol = at(&self.pending, 0);
                        let (italic, strong) = if symbol == '_' {
                            (ITALIC_UND, STRONG_UND)
                        } else {
                            (ITALIC_AST, STRONG_AST)
                        };
                        if js_len(&self.pending) == 1 {
                            if c == symbol {
                                self.pending = pending;
                                continue;
                            }
                            if !matches!(c, ' ' | '\n') {
                                self.flush();
                                self.add_token(italic);
                                self.pending = ch;
                                continue;
                            }
                        } else {
                            if c == symbol {
                                self.flush();
                                self.add_token(strong);
                                self.add_token(italic);
                                self.pending.clear();
                                continue;
                            }
                            if !matches!(c, ' ' | '\n') {
                                self.flush();
                                self.add_token(strong);
                                self.pending = ch;
                                continue;
                            }
                        }
                    }
                }
                '~' => {
                    if !matches!(self.token, IMAGE | STRIKE) {
                        if self.pending == "~" {
                            if c == '~' {
                                self.pending = pending;
                                continue;
                            }
                        } else if !matches!(c, ' ' | '\n') {
                            self.flush();
                            self.add_token(STRIKE);
                            self.pending = ch;
                            continue;
                        }
                    }
                }
                '$' => {
                    if !matches!(self.token, IMAGE | STRIKE) && self.pending == "$" {
                        if c == '$' {
                            self.token = MAYBE_EQ_BLOCK;
                            self.pending = pending;
                            continue;
                        } else if !digit(c) && !delimiter(c) {
                            self.flush();
                            self.add_token(EQUATION_INLINE);
                            self.pending = ch;
                            continue;
                        }
                    }
                }
                '[' => {
                    if !matches!(self.token, IMAGE | LINK | EQUATION_BLOCK | EQUATION_INLINE)
                        && c != ']'
                    {
                        self.flush();
                        self.add_token(LINK);
                        self.pending = ch;
                        continue;
                    }
                }
                '!' => {
                    if self.token != IMAGE && c == '[' {
                        self.flush();
                        self.add_token(IMAGE);
                        self.pending.clear();
                        continue;
                    }
                }
                ' ' => {
                    if js_len(&self.pending) == 1 && c == ' ' {
                        continue;
                    }
                }
                _ => {}
            }
            if !matches!(self.token, IMAGE | LINK | EQUATION_BLOCK | EQUATION_INLINE)
                && c == 'h'
                && matches!(self.pending.as_str(), " " | "")
            {
                self.text.push_str(&self.pending);
                self.pending = ch;
                self.token = MAYBE_URL;
                continue;
            }
            self.text.push_str(&self.pending);
            self.pending = ch;
        }
        self.flush();
    }
    pub fn snapshot(&self, show_tail: bool) -> Node {
        let mut copy = self.clone();
        if show_tail
            && copy.token == *copy.tokens.last().unwrap()
            && copy.stack.len() > 1
            && !matches!(
                copy.nodes[*copy.stack.last().unwrap()].token,
                LIST_UNORDERED | LIST_ORDERED | BLOCKQUOTE | TABLE | TABLE_ROW
            )
        {
            if let Some(c) = copy
                .pending
                .chars()
                .next()
                .filter(|_| copy.pending.chars().count() == 1)
            {
                if !"\\`*_~|<>[]()!#$+-=:^&".contains(c) && is_plain(c) {
                    copy.render_text(copy.pending.clone())
                }
            }
        }
        while copy.stack.len() > 1 {
            copy.render_end()
        }
        copy.nodes[0].clone()
    }
}
fn is_plain(c: char) -> bool {
    static P: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    P.get_or_init(|| regex::Regex::new(r"^[\pL\pN\pM\pP\pS]$").unwrap())
        .is_match(&c.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_incremental_parser_and_plain_held_tail() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/streaming-markdown-original.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let mut parser = Parser::default();
            let mut source = String::new();
            for (i, chunk) in case["chunks"].as_array().unwrap().iter().enumerate() {
                let chunk = chunk.as_str().unwrap();
                source.push_str(chunk);
                parser.write(chunk);
                let expected = &case["snapshots"][i];
                assert_eq!(
                    serde_json::to_value(parser.snapshot(true)).unwrap(),
                    expected["tree"],
                    "{} chunk{i} source{source:?}, pending {:?}/{:?}, token {}/{}",
                    case["name"],
                    parser.pending,
                    expected["pending"],
                    parser.token,
                    expected["token"]
                );
            }
        }
    }
}
fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
impl Node {
    pub fn html(&self) -> String {
        self.html_in(false)
    }
    fn html_in(&self, header: bool) -> String {
        let body = || {
            self.children
                .iter()
                .map(|c| match c {
                    Child::Text(s) => escape(s),
                    Child::Node(n) => n.html_in(header),
                })
                .collect::<String>()
        };
        if self.token == DOCUMENT {
            return body();
        }
        if self.token == TABLE {
            let mut result = String::from("<table>");
            for (i, c) in self.children.iter().enumerate() {
                if i == 0 {
                    result.push_str("<thead>")
                }
                if i == 1 {
                    result.push_str("</thead><tbody>")
                }
                result.push_str(&match c {
                    Child::Text(s) => escape(s),
                    Child::Node(n) => n.html_in(i == 0),
                });
            }
            if self.children.len() > 1 {
                result.push_str("</tbody>")
            } else if !self.children.is_empty() {
                result.push_str("</thead>")
            }
            result.push_str("</table>");
            return result;
        }
        let tag = match self.token {
            PARAGRAPH => "p",
            HEADING_1 => "h1",
            4 => "h2",
            5 => "h3",
            6 => "h4",
            7 => "h5",
            HEADING_6 => "h6",
            CODE_BLOCK | CODE_FENCE | CODE_INLINE => "code",
            ITALIC_AST | ITALIC_UND => "em",
            STRONG_AST | STRONG_UND => "strong",
            STRIKE => "s",
            LINK | RAW_URL => "a",
            IMAGE => "img",
            BLOCKQUOTE => "blockquote",
            LINE_BREAK => "br",
            RULE => "hr",
            LIST_UNORDERED => "ul",
            LIST_ORDERED => "ol",
            LIST_ITEM => "li",
            CHECKBOX => "input",
            TABLE_ROW => "tr",
            TABLE_CELL => {
                if header {
                    "th"
                } else {
                    "td"
                }
            }
            EQUATION_BLOCK => "equation-block",
            EQUATION_INLINE => "equation-inline",
            _ => "span",
        };
        let mut out = String::new();
        if matches!(self.token, CODE_BLOCK | CODE_FENCE) {
            out.push_str("<pre>")
        }
        out.push('<');
        out.push_str(tag);
        for (k, v) in &self.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            out.push_str(&escape(v));
            out.push('"')
        }
        if self.token == CHECKBOX {
            out.push_str(" type=\"checkbox\" disabled=\"\"")
        }
        out.push('>');
        if !matches!(self.token, IMAGE | LINE_BREAK | RULE | CHECKBOX) {
            out.push_str(&body());
            out.push_str("</");
            out.push_str(tag);
            out.push('>')
        }
        if matches!(self.token, CODE_BLOCK | CODE_FENCE) {
            out.push_str("</pre>")
        }
        out
    }
}
#[cfg(test)]mod dom_tests{use super::*;#[test]fn native_elements_match_original_chromium_prefix_dom(){let cases:serde_json::Value=serde_json::from_str(include_str!("../../tests/fixtures/streaming-markdown-dom.json")).unwrap();for case in cases.as_array().unwrap(){let mut parser=Parser::default();for(i,chunk)in case["chunks"].as_array().unwrap().iter().enumerate(){parser.write(chunk.as_str().unwrap());let actual=parser.snapshot(true).html();let expected=case["snapshots"][i]["html"].as_str().unwrap();let normalize=|s:&str|scraper::Html::parse_fragment(s).root_element().inner_html();assert_eq!(normalize(&actual),normalize(expected),"{} prefix{i}",case["name"]);}}}}
