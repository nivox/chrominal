use super::markdown::{ReaderLink, WrappedLine};
use crate::input::caret::{CaretDir, CaretKeymap, CaretUnit};
use crate::input::mode::SelectionMode;

#[derive(Debug, Clone)]
pub struct ReaderCaret {
    pub line: usize,
    pub col: usize,
    pub desired_col: usize,
    pub anchor: Option<(usize, usize)>,
    pub selection_mode: SelectionMode,
    pub keymap: CaretKeymap,
}

impl ReaderCaret {
    pub fn new(line: usize, col: usize) -> Self {
        Self {
            line,
            col,
            desired_col: col,
            anchor: None,
            selection_mode: SelectionMode::None,
            keymap: CaretKeymap::default(),
        }
    }

    pub fn is_selecting(&self) -> bool {
        self.anchor.is_some() && self.selection_mode.is_active()
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
        self.selection_mode = SelectionMode::None;
    }

    pub fn toggle_visual(&mut self, target: SelectionMode) {
        if self.selection_mode == target {
            self.clear_selection();
            return;
        }
        if self.anchor.is_none() {
            self.anchor = Some((self.line, self.col));
        }
        self.selection_mode = target;
    }

    pub fn ordered_selection(
        &self,
        lines: &[WrappedLine],
    ) -> Option<((usize, usize), (usize, usize))> {
        if !self.is_selecting() {
            return None;
        }
        let a = self.anchor?;
        let b = (self.line, self.col);
        match self.selection_mode {
            SelectionMode::None => None,
            SelectionMode::Line => {
                let sl = a.0.min(b.0);
                let el = a.0.max(b.0);
                let end_col = lines
                    .get(el)
                    .map(|l| l.char_len().saturating_sub(1))
                    .unwrap_or(0);
                Some(((sl, 0), (el, end_col)))
            }
            SelectionMode::Char => {
                if a <= b {
                    Some((a, b))
                } else {
                    Some((b, a))
                }
            }
        }
    }

    pub fn clamp_to_lines(&mut self, lines: &[WrappedLine]) {
        if lines.is_empty() {
            self.line = 0;
            self.col = 0;
            self.desired_col = 0;
            return;
        }
        self.line = self.line.min(lines.len() - 1);
        let max_col = lines[self.line].char_len().saturating_sub(1);
        self.col = self.col.min(max_col);
    }

    pub fn ensure_visible(&self, scroll: &mut usize, vis_h: usize) {
        let h = vis_h.max(1);
        if self.line < *scroll {
            *scroll = self.line;
        } else if self.line >= *scroll + h {
            *scroll = self.line + 1 - h;
        }
    }

    pub fn move_caret(
        &mut self,
        lines: &[WrappedLine],
        dir: CaretDir,
        unit: CaretUnit,
        count: u32,
    ) {
        if lines.is_empty() {
            return;
        }
        let steps = count.max(1) as usize;
        match unit {
            CaretUnit::Character => self.move_chars(lines, dir, steps),
            CaretUnit::Line => self.move_lines(lines, dir, steps),
            CaretUnit::Word => self.move_words(lines, dir, steps),
            CaretUnit::LineBoundary => match dir {
                CaretDir::Backward => {
                    self.col = 0;
                    self.desired_col = 0;
                }
                CaretDir::Forward => {
                    let max_col = lines[self.line].char_len().saturating_sub(1);
                    self.col = max_col;
                    self.desired_col = max_col;
                }
            },
            CaretUnit::ParagraphBoundary => self.move_paragraphs(lines, dir, steps),
        }
    }

    fn move_chars(&mut self, lines: &[WrappedLine], dir: CaretDir, steps: usize) {
        for _ in 0..steps {
            match dir {
                CaretDir::Forward => {
                    let max_col = lines[self.line].char_len().saturating_sub(1);
                    if self.col < max_col {
                        self.col += 1;
                    } else if self.line + 1 < lines.len() {
                        self.line += 1;
                        self.col = 0;
                    } else {
                        break;
                    }
                }
                CaretDir::Backward => {
                    if self.col > 0 {
                        self.col -= 1;
                    } else if self.line > 0 {
                        self.line -= 1;
                        self.col = lines[self.line].char_len().saturating_sub(1);
                    } else {
                        break;
                    }
                }
            }
        }
        self.desired_col = self.col;
    }

    fn move_lines(&mut self, lines: &[WrappedLine], dir: CaretDir, steps: usize) {
        self.line = match dir {
            CaretDir::Forward => (self.line + steps).min(lines.len() - 1),
            CaretDir::Backward => self.line.saturating_sub(steps),
        };
        let max_col = lines[self.line].char_len().saturating_sub(1);
        self.col = self.desired_col.min(max_col);
    }

    fn move_words(&mut self, lines: &[WrappedLine], dir: CaretDir, steps: usize) {
        for _ in 0..steps {
            match dir {
                CaretDir::Forward => self.step_word_forward(lines),
                CaretDir::Backward => self.step_word_backward(lines),
            }
        }
        self.desired_col = self.col;
    }

    fn step_word_forward(&mut self, lines: &[WrappedLine]) {
        let mut line = self.line;
        let mut col = self.col;
        let chars: Vec<char> = lines[line].text.chars().collect();
        // Skip current word characters.
        while col < chars.len() && is_word_char(chars[col]) {
            col += 1;
        }
        // Skip whitespace / punctuation on this or following lines.
        loop {
            let cs: Vec<char> = lines[line].text.chars().collect();
            while col < cs.len() && !is_word_char(cs[col]) {
                col += 1;
            }
            if col < cs.len() {
                self.line = line;
                self.col = col;
                return;
            }
            if line + 1 >= lines.len() {
                self.line = line;
                self.col = cs.len().saturating_sub(1);
                return;
            }
            line += 1;
            col = 0;
        }
    }

    fn step_word_backward(&mut self, lines: &[WrappedLine]) {
        let mut line = self.line;
        let mut col = self.col;
        loop {
            let cs: Vec<char> = lines[line].text.chars().collect();
            if col > 0 {
                col -= 1;
                while col > 0 && !is_word_char(cs[col]) {
                    col -= 1;
                }
                if is_word_char(cs[col]) {
                    while col > 0 && is_word_char(cs[col - 1]) {
                        col -= 1;
                    }
                    self.line = line;
                    self.col = col;
                    return;
                }
            }
            if line == 0 {
                self.line = 0;
                self.col = 0;
                return;
            }
            line -= 1;
            col = lines[line].char_len();
        }
    }

    fn move_paragraphs(&mut self, lines: &[WrappedLine], dir: CaretDir, steps: usize) {
        for _ in 0..steps {
            match dir {
                CaretDir::Forward => {
                    let mut i = self.line + 1;
                    while i < lines.len() && !lines[i].text.trim().is_empty() {
                        i += 1;
                    }
                    while i < lines.len() && lines[i].text.trim().is_empty() {
                        i += 1;
                    }
                    self.line = i.min(lines.len() - 1);
                }
                CaretDir::Backward => {
                    let mut i = self.line.saturating_sub(1);
                    while i > 0 && lines[i].text.trim().is_empty() {
                        i -= 1;
                    }
                    while i > 0 && !lines[i - 1].text.trim().is_empty() {
                        i -= 1;
                    }
                    self.line = i;
                }
            }
        }
        self.col = 0;
        self.desired_col = 0;
    }

    /// Extract selected text, joining soft-wrapped continuation lines with a space
    /// and hard line breaks with `\n`.
    pub fn selected_text(&self, lines: &[WrappedLine]) -> Option<String> {
        let ((sl, sc), (el, ec)) = self.ordered_selection(lines)?;
        if sl >= lines.len() {
            return None;
        }
        let end_l = el.min(lines.len() - 1);
        let mut out = String::new();
        for (l_idx, line) in lines.iter().enumerate().take(end_l + 1).skip(sl) {
            let chars: Vec<char> = line.text.chars().collect();
            if l_idx > sl {
                if line.soft_wrapped {
                    if !out.ends_with(' ') && !out.is_empty() {
                        out.push(' ');
                    }
                } else {
                    out.push('\n');
                }
            }
            if chars.is_empty() {
                continue;
            }
            let from = if l_idx == sl { sc.min(chars.len()) } else { 0 };
            let to = if l_idx == end_l {
                (ec + 1).min(chars.len())
            } else {
                chars.len()
            };
            if from < to {
                let slice: String = chars[from..to].iter().collect();
                let piece = if l_idx > sl && line.soft_wrapped {
                    slice.trim_start()
                } else {
                    slice.as_str()
                };
                out.push_str(piece);
            }
        }
        Some(out)
    }

    pub fn link_at_caret<'a>(
        &self,
        lines: &[WrappedLine],
        links: &'a [ReaderLink],
    ) -> Option<&'a ReaderLink> {
        let line = lines.get(self.line)?;
        let span = line
            .links
            .iter()
            .find(|s| self.col >= s.start_col && self.col < s.end_col)?;
        links.get(span.link_id)
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}
