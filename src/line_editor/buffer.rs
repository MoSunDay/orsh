//! UTF-8 aware editable command buffer with Emacs/Vi word motions, kill ring, undo, and suggestion acceptance.

/// Mutable text buffer for interactive command-line editing.
#[derive(Debug, Clone, Default)]
pub struct EditBuffer {
    text: String,
    cursor: usize,
    kill_ring: String,
    undo_stack: Vec<(String, usize)>,
}

impl EditBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn at_end(&self) -> bool {
        self.cursor == self.text.len()
    }

    pub fn clear(&mut self) {
        self.push_undo();
        self.text.clear();
        self.cursor = 0;
    }

    pub fn set_text(&mut self, s: String) {
        self.push_undo();
        self.cursor = s.len();
        self.text = s;
    }

    pub fn replace_range(&mut self, start: usize, end: usize, replacement: &str) {
        let s = start.min(self.text.len());
        let e = end.min(self.text.len()).max(s);
        self.push_undo();
        self.text.replace_range(s..e, replacement);
        self.cursor = s + replacement.len();
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= 128 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push((self.text.clone(), self.cursor));
    }

    pub fn undo(&mut self) -> bool {
        if let Some((prev, pos)) = self.undo_stack.pop() {
            self.text = prev;
            self.cursor = pos.min(self.text.len());
            true
        } else {
            false
        }
    }

    pub fn insert_char(&mut self, c: char) {
        self.push_undo();
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.push_undo();
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.push_undo();
        let prev = prev_char_boundary(&self.text, self.cursor);
        self.text.drain(prev..self.cursor);
        self.cursor = prev;
        true
    }

    pub fn delete_char(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        self.push_undo();
        let next = next_char_boundary(&self.text, self.cursor);
        self.text.drain(self.cursor..next);
        true
    }

    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = prev_char_boundary(&self.text, self.cursor);
        }
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor = next_char_boundary(&self.text, self.cursor);
        }
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.text.len();
    }

    pub fn move_word_left(&mut self) {
        self.cursor = word_left_pos(&self.text, self.cursor);
    }

    pub fn move_word_right(&mut self) {
        self.cursor = word_right_pos(&self.text, self.cursor);
    }

    /// Kills from cursor to end of line (`Ctrl+K`).
    pub fn kill_to_end(&mut self) {
        if self.cursor < self.text.len() {
            self.push_undo();
            self.kill_ring = self.text[self.cursor..].to_owned();
            self.text.truncate(self.cursor);
        }
    }

    /// Kills from start of line to cursor (`Ctrl+U`).
    pub fn kill_to_start(&mut self) {
        if self.cursor > 0 {
            self.push_undo();
            self.kill_ring = self.text[..self.cursor].to_owned();
            self.text.drain(..self.cursor);
            self.cursor = 0;
        }
    }

    /// Kills previous word (`Ctrl+W` / `Alt+Backspace`).
    pub fn kill_word_back(&mut self) {
        let start = word_left_pos(&self.text, self.cursor);
        if start < self.cursor {
            self.push_undo();
            self.kill_ring = self.text[start..self.cursor].to_owned();
            self.text.drain(start..self.cursor);
            self.cursor = start;
        }
    }

    /// Kills next word (`Alt+D`).
    pub fn kill_word_forward(&mut self) {
        let end = word_right_pos(&self.text, self.cursor);
        if end > self.cursor {
            self.push_undo();
            self.kill_ring = self.text[self.cursor..end].to_owned();
            self.text.drain(self.cursor..end);
        }
    }

    /// Yanks last killed text (`Ctrl+Y`).
    pub fn yank(&mut self) {
        if !self.kill_ring.is_empty() {
            let k = self.kill_ring.clone();
            self.insert_str(&k);
        }
    }

    /// Accepts full ghost autosuggestion suffix.
    pub fn accept_suggestion_full(&mut self, suffix: &str) {
        self.insert_str(suffix);
    }

    /// Accepts the next word segment of a ghost autosuggestion (`Alt+F` / `Ctrl+Right`).
    pub fn accept_suggestion_word(&mut self, suffix: &str) {
        let end = word_right_pos(suffix, 0);
        let chunk = if end == 0 { suffix } else { &suffix[..end] };
        self.insert_str(chunk);
    }
}

fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let mut i = pos.saturating_sub(1);
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, pos: usize) -> usize {
    if pos >= s.len() {
        return s.len();
    }
    pos + s[pos..].chars().next().map_or(0, char::len_utf8)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn word_left_pos(s: &str, pos: usize) -> usize {
    let prefix = &s[..pos];
    let mut it = prefix.char_indices().rev().peekable();
    while let Some(&(_, c)) = it.peek() {
        if !is_word_char(c) {
            it.next();
        } else {
            break;
        }
    }
    let mut boundary = 0;
    for (idx, c) in it {
        if !is_word_char(c) {
            boundary = idx + c.len_utf8();
            break;
        }
    }
    boundary
}

fn word_right_pos(s: &str, pos: usize) -> usize {
    let rest = &s[pos..];
    let mut it = rest.char_indices().peekable();
    while let Some(&(_, c)) = it.peek() {
        if !is_word_char(c) {
            it.next();
        } else {
            break;
        }
    }
    for (idx, c) in it {
        if !is_word_char(c) {
            return pos + idx;
        }
    }
    s.len()
}
