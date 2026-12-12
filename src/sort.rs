use std::{cmp::Ordering, path::Path};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::Entry;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum ViewMode {
    #[default]
    Icons,
    Details,
    Compact,
    Plain,
    Columns,
    List,
    Gallery,
}

impl ViewMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
            Self::Details => "Details",
            Self::Compact => "Compact",
            Self::Plain => "Plain",
            Self::Columns => "Columns",
            Self::List => "List",
            Self::Gallery => "Gallery",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Icons => Self::Details,
            Self::Details => Self::Compact,
            Self::Compact => Self::Plain,
            Self::Plain => Self::Columns,
            Self::Columns => Self::List,
            Self::List => Self::Gallery,
            Self::Gallery => Self::Icons,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
    Extension,
}

impl SortKey {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Modified",
            Self::Extension => "Type",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Name => Self::Size,
            Self::Size => Self::Modified,
            Self::Modified => Self::Extension,
            Self::Extension => Self::Name,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum SortOrder {
    #[default]
    Ascending,
    Descending,
}

impl SortOrder {
    pub(crate) fn flip(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    pub(crate) fn arrow(self) -> &'static str {
        match self {
            Self::Ascending => "↑",
            Self::Descending => "↓",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct SortConfig {
    pub key: SortKey,
    pub order: SortOrder,
    pub directories_first: bool,
}

impl Default for SortConfig {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            order: SortOrder::Ascending,
            directories_first: true,
        }
    }
}

impl SortConfig {
    pub(crate) fn select_column(&mut self, key: SortKey) {
        if self.key == key {
            self.order = self.order.flip();
        } else {
            self.key = key;
            self.order = match key {
                SortKey::Size | SortKey::Modified => SortOrder::Descending,
                SortKey::Name | SortKey::Extension => SortOrder::Ascending,
            };
        }
    }

    pub(crate) fn badge(self) -> String {
        format!("{} {}", self.key.label(), self.order.arrow())
    }
}

pub(crate) fn sort_entries(entries: &mut [Entry], config: SortConfig) {
    entries.sort_by(|left, right| {
        if config.directories_first {
            let dir_cmp = right.directory.cmp(&left.directory);
            if dir_cmp != Ordering::Equal {
                return dir_cmp;
            }
        }
        let primary = match config.key {
            SortKey::Name => compare_names(left, right),
            SortKey::Size => left.byte_len().cmp(&right.byte_len()),
            SortKey::Modified => {
                let l = left.metadata.as_ref().and_then(|m| m.modified().ok());
                let r = right.metadata.as_ref().and_then(|m| m.modified().ok());
                l.cmp(&r)
            }
            SortKey::Extension => {
                let l = Path::new(&left.name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                let r = Path::new(&right.name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                l.cmp(&r)
            }
        };
        let ordered = match config.order {
            SortOrder::Ascending => primary,
            SortOrder::Descending => primary.reverse(),
        };
        ordered.then_with(|| compare_names(left, right))
    });
}

fn compare_names(left: &Entry, right: &Entry) -> Ordering {
    let l = left.name.to_string_lossy();
    let r = right.name.to_string_lossy();
    natural_cmp(&l, &r).then_with(|| left.name.cmp(&right.name))
}

/// Case-insensitive natural comparison so "file2.txt" sorts before "file10.txt".
fn natural_cmp(left: &str, right: &str) -> Ordering {
    let mut li = left.chars().peekable();
    let mut ri = right.chars().peekable();
    loop {
        match (li.peek().copied(), ri.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(lc), Some(rc)) if lc.is_ascii_digit() && rc.is_ascii_digit() => {
                let mut l_zeros = 0usize;
                while li.peek() == Some(&'0') {
                    li.next();
                    l_zeros += 1;
                }
                let mut r_zeros = 0usize;
                while ri.peek() == Some(&'0') {
                    ri.next();
                    r_zeros += 1;
                }
                let mut l_digits = String::new();
                while let Some(&c) = li.peek() {
                    if c.is_ascii_digit() {
                        l_digits.push(c);
                        li.next();
                    } else {
                        break;
                    }
                }
                let mut r_digits = String::new();
                while let Some(&c) = ri.peek() {
                    if c.is_ascii_digit() {
                        r_digits.push(c);
                        ri.next();
                    } else {
                        break;
                    }
                }
                let cmp = l_digits
                    .len()
                    .cmp(&r_digits.len())
                    .then_with(|| l_digits.cmp(&r_digits))
                    .then_with(|| l_zeros.cmp(&r_zeros));
                if cmp != Ordering::Equal {
                    return cmp;
                }
            }
            (Some(lc), Some(rc)) => {
                li.next();
                ri.next();
                let cmp = lc.to_lowercase().cmp(rc.to_lowercase());
                if cmp != Ordering::Equal {
                    return cmp;
                }
            }
        }
    }
}

/// Editable single-line text field with full cursor movement.
#[derive(Clone, Debug)]
pub(crate) struct TextBuffer {
    pub text: String,
    /// Byte offset into `text`, always on a UTF-8 char boundary.
    pub cursor: usize,
}

impl TextBuffer {
    pub(crate) fn new(text: String) -> Self {
        let cursor = text.len();
        Self { text, cursor }
    }

    pub(crate) fn with_cursor(text: String, cursor: usize) -> Self {
        let mut clamped = cursor.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        Self {
            text,
            cursor: clamped,
        }
    }

    pub(crate) fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    pub(crate) fn insert_str(&mut self, value: &str) {
        self.clamp_cursor();
        let filtered: String = value.chars().filter(|ch| !ch.is_control()).collect();
        self.text.insert_str(self.cursor, &filtered);
        self.cursor += filtered.len();
    }

    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> bool {
        self.clamp_cursor();
        match (key.code, key.modifiers) {
            (KeyCode::Left, KeyModifiers::NONE) => {
                if let Some((index, _)) = self.text[..self.cursor].char_indices().next_back() {
                    self.cursor = index;
                }
                true
            }
            (KeyCode::Right, KeyModifiers::NONE) => {
                if let Some(ch) = self.text[self.cursor..].chars().next() {
                    self.cursor += ch.len_utf8();
                }
                true
            }
            (KeyCode::Left, KeyModifiers::CONTROL) => {
                self.cursor = prev_word_boundary(&self.text, self.cursor);
                true
            }
            (KeyCode::Right, KeyModifiers::CONTROL) => {
                self.cursor = next_word_boundary(&self.text, self.cursor);
                true
            }
            (KeyCode::Home, _) | (KeyCode::Char('a'), KeyModifiers::CONTROL) => {
                self.cursor = 0;
                true
            }
            (KeyCode::End, _) | (KeyCode::Char('e'), KeyModifiers::CONTROL) => {
                self.cursor = self.text.len();
                true
            }
            (KeyCode::Backspace, _) => {
                if let Some((index, _)) = self.text[..self.cursor].char_indices().next_back() {
                    self.text.remove(index);
                    self.cursor = index;
                }
                true
            }
            (KeyCode::Delete, _) => {
                if self.cursor < self.text.len() {
                    self.text.remove(self.cursor);
                }
                true
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.text.clear();
                self.cursor = 0;
                true
            }
            (KeyCode::Char('k'), KeyModifiers::CONTROL) => {
                self.text.truncate(self.cursor);
                true
            }
            (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                let start = prev_word_boundary(&self.text, self.cursor);
                self.text.drain(start..self.cursor);
                self.cursor = start;
                true
            }
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) if !ch.is_control() => {
                self.text.insert(self.cursor, ch);
                self.cursor += ch.len_utf8();
                true
            }
            _ => false,
        }
    }

    pub(crate) fn prefix(&self) -> &str {
        let mut idx = self.cursor.min(self.text.len());
        while idx > 0 && !self.text.is_char_boundary(idx) {
            idx -= 1;
        }
        &self.text[..idx]
    }

    fn clamp_cursor(&mut self) {
        if self.cursor > self.text.len() {
            self.cursor = self.text.len();
        }
        while self.cursor > 0 && !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
    }
}

fn prev_word_boundary(text: &str, cursor: usize) -> usize {
    let before = &text[..cursor];
    let trimmed_len = before
        .trim_end_matches(|c: char| c.is_whitespace() || c == '/')
        .len();
    let trimmed = &before[..trimmed_len];
    trimmed
        .rfind(|c: char| c.is_whitespace() || c == '/')
        .map_or(0, |index| index + 1)
}

fn next_word_boundary(text: &str, cursor: usize) -> usize {
    let after = &text[cursor..];
    let mut iter = after.char_indices().peekable();
    while let Some(&(_, c)) = iter.peek() {
        if c.is_whitespace() || c == '/' {
            iter.next();
        } else {
            break;
        }
    }
    while let Some(&(i, c)) = iter.peek() {
        if c.is_whitespace() || c == '/' {
            return cursor + i;
        }
        iter.next();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sorting_orders_numbers_humanly() {
        assert_eq!(natural_cmp("file2.txt", "file10.txt"), Ordering::Less);
        assert_eq!(natural_cmp("Photo_1.jpg", "photo_2.jpg"), Ordering::Less);
        assert_eq!(natural_cmp("a10", "a2"), Ordering::Greater);
    }

    #[test]
    fn text_buffer_supports_cursor_editing_and_unicode() {
        let mut buf = TextBuffer::new("héllo.txt".into());
        buf.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        buf.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        buf.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        buf.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        buf.handle_key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));
        assert_eq!(buf.text, "héllo!.txt");
        buf.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        buf.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        assert_eq!(buf.text, "éllo!.txt");
        buf.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        buf.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(buf.text, "");
    }
}
