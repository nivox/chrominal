#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    OpenCurrent,
    OpenNewTab,
    FindForward,
    FindBackward,
    Command,
}

#[derive(Debug, Clone)]
pub struct PromptState {
    pub kind: PromptKind,
    pub text: String,
    /// Byte index into `text` (always on a UTF-8 char boundary).
    pub cursor: usize,
}

impl PromptState {
    pub fn new(kind: PromptKind, initial: &str) -> Self {
        Self {
            kind,
            text: initial.to_string(),
            cursor: initial.len(),
        }
    }

    pub fn prefix(&self) -> &'static str {
        match self.kind {
            PromptKind::OpenCurrent => "o ",
            PromptKind::OpenNewTab => "O ",
            PromptKind::FindForward => "/",
            PromptKind::FindBackward => "?",
            PromptKind::Command => ":",
        }
    }

    pub fn cursor_chars(&self) -> usize {
        self.text[..self.cursor].chars().count()
    }

    pub fn insert_char(&mut self, ch: char) {
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub fn insert_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = prev_char_boundary(&self.text, self.cursor);
        self.text.drain(prev..self.cursor);
        self.cursor = prev;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let next = next_char_boundary(&self.text, self.cursor);
        self.text.drain(self.cursor..next);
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

    pub fn kill_to_start(&mut self) {
        self.text.drain(..self.cursor);
        self.cursor = 0;
    }

    pub fn delete_word_back(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let mut idx = self.cursor;
        while idx > 0 {
            let prev = prev_char_boundary(&self.text, idx);
            if !self.text[prev..idx].chars().all(char::is_whitespace) {
                break;
            }
            idx = prev;
        }
        while idx > 0 {
            let prev = prev_char_boundary(&self.text, idx);
            if self.text[prev..idx].chars().all(char::is_whitespace) {
                break;
            }
            idx = prev;
        }
        self.text.drain(idx..self.cursor);
        self.cursor = idx;
    }
}

fn prev_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.saturating_sub(1);
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn next_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = (idx + 1).min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_utf8_prompt_cleanly() {
        let mut p = PromptState::new(PromptKind::OpenCurrent, "hello café");
        assert_eq!(p.cursor_chars(), 10);
        p.backspace();
        assert_eq!(p.text, "hello caf");
        p.move_left();
        p.insert_char('X');
        assert_eq!(p.text, "hello caXf");
        p.delete_word_back();
        assert_eq!(p.text, "hello f");
        p.move_home();
        p.delete();
        assert_eq!(p.text, "ello f");
        p.move_end();
        p.kill_to_start();
        assert_eq!(p.text, "");
    }
}
