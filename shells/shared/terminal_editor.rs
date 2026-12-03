//! Process-local terminal editing. The same draft and cell map back both terminal screens.
use achbit_kernel_client::PluginSelectionInput;
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileTarget {
    Bound { workspace: String, path: String },
    Startup { root: String, path: String },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    Plugin(PluginSelectionInput),
    File(FileTarget),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub range: Range<usize>,
    pub binding: Binding,
}
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub cursor: usize,
    pub marks: Vec<Mark>,
    pub extra_plugins: Vec<PluginSelectionInput>,
}
impl Draft {
    pub fn from_text(text: String) -> Self {
        let cursor = text.len();
        Self {
            text,
            cursor,
            ..Self::default()
        }
    }
    pub fn plugins(&self) -> impl Iterator<Item = &PluginSelectionInput> {
        self.extra_plugins
            .iter()
            .chain(self.marks.iter().filter_map(|m| match &m.binding {
                Binding::Plugin(p) => Some(p),
                _ => None,
            }))
    }
    pub fn files(&self) -> impl Iterator<Item = &FileTarget> {
        self.marks.iter().filter_map(|m| match &m.binding {
            Binding::File(f) => Some(f),
            _ => None,
        })
    }
}

#[derive(Default, Debug)]
pub struct Editor {
    pub draft: Draft,
    undo: VecDeque<Draft>,
    history: VecDeque<Draft>,
    browse: Option<(usize, Draft)>,
    search: Option<(String, Draft, usize)>,
    typing: bool,
    preferred: Option<usize>,
}
impl From<&str> for Editor {
    fn from(s: &str) -> Self {
        Self {
            draft: Draft::from_text(s.into()),
            ..Self::default()
        }
    }
}
impl Editor {
    pub fn text(&self) -> &str {
        &self.draft.text
    }
    pub fn reset_text(&mut self) {
        let keep = std::mem::take(&mut self.draft.extra_plugins);
        self.reset_draft();
        self.draft.extra_plugins = keep;
    }
    pub fn reset_draft(&mut self) {
        self.draft = Draft::default();
        self.undo.clear();
        self.browse = None;
        self.search = None;
        self.typing = false;
        self.preferred = None;
    }
    pub fn clear(&mut self) {
        self.replace(0..self.text().len(), "", None);
    }
    fn save(&mut self) {
        push_bounded(&mut self.undo, self.draft.clone());
        self.typing = false;
        self.preferred = None;
        self.browse = None;
    }
    fn replace_inner(&mut self, mut area: Range<usize>, text: &str, binding: Option<Binding>) {
        // Markers are atomic: edits through a mention remove the entire bound object.
        for mark in &self.draft.marks {
            if mark.range.start < area.end && area.start < mark.range.end {
                area.start = area.start.min(mark.range.start);
                area.end = area.end.max(mark.range.end);
            }
        }
        self.draft.marks.retain_mut(|mark| {
            if mark.range.start >= area.end {
                mark.range = mark.range.start - area.len() + text.len()
                    ..mark.range.end - area.len() + text.len();
                true
            } else {
                mark.range.end <= area.start
            }
        });
        self.draft.text.replace_range(area.clone(), text);
        self.draft.cursor = area.start + text.len();
        if let Some(binding) = binding {
            self.draft.marks.push(Mark {
                range: area.start..self.draft.cursor,
                binding,
            });
            self.draft.text.insert(self.draft.cursor, ' ');
            for mark in &mut self.draft.marks {
                if mark.range.start >= self.draft.cursor {
                    mark.range.start += 1;
                    mark.range.end += 1
                }
            }
            self.draft.cursor += 1;
        }
        // Inserting next to a combining mark or a ZWJ can merge two previously separate clusters.
        if self.draft.cursor < self.text().len() {
            let p = self.draft.cursor;
            self.draft.cursor = self
                .text()
                .grapheme_indices(true)
                .map(|(n, _)| n)
                .find(|n| *n >= p)
                .unwrap_or(self.text().len());
        }
    }
    pub fn replace(&mut self, range: Range<usize>, s: &str, b: Option<Binding>) {
        self.save();
        self.replace_inner(range, s, b)
    }
    pub fn insert(&mut self, s: &str, typing: bool) {
        if !(typing && self.typing) {
            self.save()
        }
        self.typing = typing;
        let p = self.draft.cursor;
        self.replace_inner(p..p, s, None)
    }
    pub fn paste(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        let s: String = s
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\t' | '\n'))
            .collect();
        if !s.is_empty() {
            self.insert(&s, false)
        }
    }
    pub fn undo(&mut self) {
        if let Some(d) = self.undo.pop_back() {
            self.draft = d
        }
        self.typing = false;
        self.browse = None;
        self.preferred = None;
    }
    fn step(&self, back: bool) -> usize {
        let p = self.draft.cursor;
        if back {
            self.draft
                .marks
                .iter()
                .find(|m| m.range.end == p)
                .map(|m| m.range.start)
                .unwrap_or_else(|| {
                    self.text()[..p]
                        .grapheme_indices(true)
                        .next_back()
                        .map_or(0, |(i, _)| i)
                })
        } else {
            self.draft
                .marks
                .iter()
                .find(|m| m.range.start == p)
                .map(|m| m.range.end)
                .unwrap_or_else(|| p + self.text()[p..].graphemes(true).next().map_or(0, str::len))
        }
    }
    fn word(&self, back: bool) -> usize {
        let p = self.draft.cursor;
        let mut moved = 0;
        let mut nonspace = false;
        let mut advance = |g: &str| {
            let space = g.chars().all(char::is_whitespace);
            if nonspace && space {
                return false;
            }
            nonspace |= !space;
            moved += g.len();
            true
        };
        if back {
            for g in self.text()[..p].graphemes(true).rev() {
                if !advance(g) {
                    break;
                }
            }
            p - moved
        } else {
            for g in self.text()[p..].graphemes(true) {
                if !advance(g) {
                    break;
                }
            }
            p + moved
        }
    }
    fn move_to(&mut self, n: usize) {
        let old = self.draft.cursor;
        self.draft.cursor = self
            .draft
            .marks
            .iter()
            .find(|m| m.range.start < n && n < m.range.end)
            .map_or(n, |m| if n < old { m.range.start } else { m.range.end });
        self.typing = false;
    }
    pub fn backspace(&mut self) {
        let p = self.draft.cursor;
        if p > 0 {
            self.replace(self.step(true)..p, "", None)
        }
    }
    pub fn remember(&mut self, mut d: Draft) {
        // Recall an accepted message for further typing; the unsent draft keeps its own caret.
        d.cursor = d.text.len();
        if !d.text.trim().is_empty() && self.history.back() != Some(&d) {
            push_bounded(&mut self.history, d)
        }
        self.browse = None;
    }
    fn recall(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let (i, saved) = self
            .browse
            .take()
            .unwrap_or_else(|| (self.history.len(), self.draft.clone()));
        let i = if older {
            i.saturating_sub(1)
        } else {
            (i + 1).min(self.history.len())
        };
        self.typing = false;
        self.undo.clear();
        if i == self.history.len() {
            self.draft = saved
        } else {
            self.draft = self.history[i].clone();
            self.browse = Some((i, saved));
        }
    }
    pub fn search_query(&self) -> Option<&str> {
        self.search.as_ref().map(|(q, _, _)| q.as_str())
    }
    pub fn stop_search(&mut self) {
        if let Some((_, saved, _)) = self.search.take() {
            self.draft = saved;
        }
    }
    fn search_key(&mut self, k: KeyEvent) -> bool {
        let Some((mut query, saved, mut skip)) = self.search.take() else {
            return false;
        };
        match (k.code, k.modifiers) {
            (K::Esc, _) => {
                self.draft = saved;
                return true;
            }
            (K::Enter, _) => return true,
            (K::Char('r'), M::CONTROL) | (K::Up, _) => skip += 1,
            (K::Down, _) => skip = skip.saturating_sub(1),
            (K::Backspace, _) => {
                if let Some((i, _)) = query.grapheme_indices(true).next_back() {
                    query.truncate(i)
                }
                skip = 0
            }
            (K::Char(c), m) if !m.intersects(M::CONTROL | M::ALT) && !c.is_control() => {
                query.push(c);
                skip = 0
            }
            _ => {
                self.search = Some((query, saved, skip));
                return true;
            }
        }
        let mut hits = self
            .history
            .iter()
            .rev()
            .filter(|d| d.text.contains(&query));
        let count = hits.clone().count();
        skip = skip.min(count.saturating_sub(1));
        self.draft = hits.nth(skip).cloned().unwrap_or_else(|| saved.clone());
        self.search = Some((query, saved, skip));
        true
    }
    /// False leaves Enter, Tab, Esc and application hotkeys to the owning surface.
    pub fn key(&mut self, k: KeyEvent, width: u16) -> bool {
        if self.search_key(k) {
            return true;
        }
        let p = self.draft.cursor;
        let ctrl = k.modifiers.contains(M::CONTROL);
        let alt = k.modifiers.contains(M::ALT);
        if !matches!(k.code, K::Up | K::Down) {
            self.preferred = None;
        }
        match k.code {
            K::Char('r') if ctrl => {
                self.search = Some((String::new(), self.draft.clone(), 0));
                self.typing = false;
                if let Some(d) = self.history.back() {
                    self.draft = d.clone()
                }
            }
            K::Left | K::Right => {
                let b = k.code == K::Left;
                let n = if ctrl || alt {
                    self.word(b)
                } else {
                    self.step(b)
                };
                self.move_to(n)
            }
            K::Home | K::Char('a') if k.code == K::Home || ctrl => {
                self.move_to(self.text()[..p].rfind('\n').map_or(0, |i| i + 1))
            }
            K::End | K::Char('e') if k.code == K::End || ctrl => {
                self.move_to(p + self.text()[p..].find('\n').unwrap_or(self.text().len() - p))
            }
            K::Backspace if !alt && !ctrl => self.backspace(),
            K::Char('w') | K::Backspace if ctrl || alt => {
                let n = self.word(true);
                if n < p {
                    self.replace(n..p, "", None)
                }
            }
            K::Delete => {
                let n = self.step(false);
                if n > p {
                    self.replace(p..n, "", None)
                }
            }
            K::Char('u') if alt => self.undo(),
            K::Char('_' | '/' | '7') if ctrl => self.undo(),
            K::Char('z') if ctrl && cfg!(windows) => self.undo(),
            K::Up | K::Down => {
                let layout = self.layout(width);
                let (row, col) = layout.cursor;
                let back = k.code == K::Up;
                let next = if back {
                    row.checked_sub(1)
                } else {
                    (row + 1 < layout.rows.len()).then_some(row + 1)
                };
                if let Some(row) = next {
                    let col = *self.preferred.get_or_insert(col);
                    self.move_to(layout.offset(row, col))
                } else {
                    self.recall(back)
                }
            }
            K::Enter if k.modifiers.intersects(M::ALT | M::SHIFT) => self.insert("\n", false),
            K::Char(c) if !ctrl && !alt && !c.is_control() => self.insert(&c.to_string(), true),
            _ => return false,
        }
        true
    }
    pub fn layout(&self, width: u16) -> Layout {
        Layout::new(self.text(), self.draft.cursor, width)
    }
}
fn push_bounded(stack: &mut VecDeque<Draft>, d: Draft) {
    const BYTES: usize = 1024 * 1024;
    if d.text.len() > BYTES {
        stack.clear();
        return;
    }
    stack.push_back(d);
    let mut bytes: usize = stack.iter().map(|x| x.text.len()).sum();
    while stack.len() > 64 || bytes > BYTES {
        bytes -= stack.pop_front().unwrap().text.len();
    }
}

/// Plain, cell-wrapped rows for inspecting long parameters without emitting control sequences.
pub fn wrapped_lines(text: &str, width: u16) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut col = 0;
    for g in text.graphemes(true) {
        if g == "\n" {
            rows.push(String::new());
            col = 0;
            continue;
        }
        let g = if g == "\t" {
            "    "
        } else if g.chars().any(char::is_control) {
            "�"
        } else {
            g
        };
        if col > 0 && col + g.width() > usize::from(width.max(1)) {
            rows.push(String::new());
            col = 0
        }
        rows.last_mut().unwrap().push_str(g);
        col += g.width()
    }
    rows
}

pub struct Layout {
    pub rows: Vec<String>,
    pub cursor: (usize, usize),
    stops: Vec<Vec<(usize, usize)>>,
}
impl Layout {
    fn new(text: &str, cursor: usize, width: u16) -> Self {
        let width = usize::from(width.max(1));
        let mut r = Self {
            rows: vec![String::new()],
            cursor: (0, 0),
            stops: vec![vec![]],
        };
        let mut col = 0;
        for (i, g) in text
            .grapheme_indices(true)
            .chain(std::iter::once((text.len(), "")))
        {
            let shown = if g == "\t" { "    " } else { g };
            let w = if g.is_empty() { 1 } else { shown.width() };
            if g != "\n" && col > 0 && col + w > width {
                r.rows.push(String::new());
                r.stops.push(vec![]);
                col = 0;
            }
            r.stops.last_mut().unwrap().push((col, i));
            if i == cursor {
                r.cursor = (r.rows.len() - 1, col)
            }
            if g == "\n" {
                r.rows.push(String::new());
                r.stops.push(vec![]);
                col = 0
            } else {
                r.rows.last_mut().unwrap().push_str(shown);
                col += w
            }
        }
        r
    }
    fn offset(&self, row: usize, col: usize) -> usize {
        self.stops[row]
            .iter()
            .rev()
            .find(|(c, _)| *c <= col)
            .unwrap()
            .1
    }
}

#[derive(Default)]
pub struct Interrupt {
    armed: Option<Instant>,
    pending: Option<(String, String)>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum InterruptAction {
    Quit,
    Cancel,
    Clear,
    Hint,
}
impl Interrupt {
    pub fn disarm(&mut self) {
        self.armed = None
    }
    pub fn failed(&mut self) {
        // A cancellation rejected during settlement must not swallow a deliberate second quit press.
        self.pending = None;
    }
    pub fn press(
        &mut self,
        now: Instant,
        run: Option<(&str, &str)>,
        has_draft: bool,
    ) -> InterruptAction {
        if self
            .armed
            .take()
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1))
        {
            return InterruptAction::Quit;
        }
        self.armed = Some(now);
        if let Some((s, r)) = run {
            if self
                .pending
                .as_ref()
                .is_some_and(|(sid, rid)| sid == s && rid == r)
            {
                return InterruptAction::Hint;
            }
            self.pending = Some((s.into(), r.into()));
            InterruptAction::Cancel
        } else if has_draft {
            InterruptAction::Clear
        } else {
            InterruptAction::Hint
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(k: K) -> KeyEvent {
        KeyEvent::new(k, M::NONE)
    }
    #[test]
    fn middle_graphemes_cell_wrap_and_undo() {
        let mut e = Editor::default();
        e.paste("中e\u{301}👩‍💻\r\n末");
        e.key(key(K::Home), 4);
        e.backspace();
        e.key(key(K::Left), 4);
        e.key(key(K::Delete), 4);
        assert_eq!(e.text(), "中e\u{301}末");
        e.undo();
        assert_eq!(e.text(), "中e\u{301}👩‍💻末");
        assert_eq!(e.layout(4).cursor, (1, 0));
    }
    #[test]
    fn recall_restores_draft_and_search_never_submits() {
        let mut e = Editor::default();
        e.remember(Draft::from_text("old 你好".into()));
        e.insert("keep", false);
        e.key(key(K::Up), 40);
        assert_eq!(e.text(), "old 你好");
        e.key(key(K::Down), 40);
        assert_eq!(e.text(), "keep");
        e.key(KeyEvent::new(K::Char('r'), M::CONTROL), 40);
        e.key(key(K::Char('好')), 40);
        assert_eq!(e.text(), "old 你好");
        assert!(e.key(key(K::Esc), 40));
        assert_eq!(e.text(), "keep");
    }
    #[test]
    fn mention_moves_atomically_and_undo_restores_identity() {
        let mut e = Editor::default();
        e.insert("x @a end", false);
        e.replace(
            2..4,
            "@A",
            Some(Binding::File(FileTarget::Bound {
                workspace: "w".into(),
                path: "A".into(),
            })),
        );
        e.key(key(K::Home), 40);
        e.insert("中", false);
        assert_eq!(e.draft.marks[0].range, 5..7);
        e.key(key(K::Right), 40);
        e.key(key(K::Right), 40);
        e.key(key(K::Delete), 40);
        assert_eq!(e.draft.files().count(), 0);
        e.undo();
        assert_eq!(e.draft.files().count(), 1);
    }
}
