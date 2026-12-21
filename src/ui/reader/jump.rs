use std::collections::HashMap;

use super::markdown::{ReaderLink, WrappedLine};
use crate::hints::{resolve_prefix_jump, PrefixJumpMatch};
use crate::input::mode::SelectionMode;
use crate::term::input::KeyCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderJumpDest {
    Link {
        new_tab: bool,
    },
    Caret {
        selection: SelectionMode,
        extend_selection: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ReaderJumpCandidate {
    pub line_idx: usize,
    pub start_col: usize,
    pub words: Vec<(String, usize, usize)>, // (lowercase_word, line_idx, start_col)
    pub link_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ReaderJumpState {
    pub dest: ReaderJumpDest,
    pub return_to_caret: bool,
    pub query: String,
    pub candidates: Vec<ReaderJumpCandidate>,
    pub hints: Vec<(usize, char)>, // (candidate_idx, conflict-free 1-char label)
}

pub enum ReaderJumpOutcome {
    Continue,
    Cancelled,
    Notice(String),
    ActivatedLink {
        url: String,
        new_tab: bool,
    },
    ActivatedCaret {
        line: usize,
        col: usize,
        selection: SelectionMode,
        extend_selection: bool,
    },
}

impl ReaderJumpState {
    pub fn start(
        dest: ReaderJumpDest,
        return_to_caret: bool,
        lines: &[WrappedLine],
        links: &[ReaderLink],
        scroll: usize,
        vis_h: usize,
    ) -> Self {
        let candidates = match dest {
            ReaderJumpDest::Link { .. } => collect_link_candidates(lines, links, scroll, vis_h),
            ReaderJumpDest::Caret { .. } => collect_word_candidates(lines, scroll, vis_h),
        };
        Self {
            dest,
            return_to_caret,
            query: String::new(),
            candidates,
            hints: Vec::new(),
        }
    }

    pub fn recompute(&mut self) -> ReaderJumpOutcome {
        if self.query.is_empty() {
            self.hints.clear();
            return ReaderJumpOutcome::Continue;
        }
        let q = self.query.clone();
        match resolve_prefix_jump(
            self.candidates.len(),
            &q,
            |i| {
                self.candidates[i]
                    .words
                    .iter()
                    .map(|w| w.0.clone())
                    .collect()
            },
            |_| 0,
        ) {
            PrefixJumpMatch::NoMatches => {
                self.hints.clear();
                ReaderJumpOutcome::Notice(format!("No matches for '{q}'"))
            }
            PrefixJumpMatch::Single(idx) => self.activate_candidate(idx),
            PrefixJumpMatch::Hints(pairs) => {
                self.hints = pairs;
                ReaderJumpOutcome::Continue
            }
            PrefixJumpMatch::TooMany => {
                self.hints.clear();
                ReaderJumpOutcome::Continue
            }
        }
    }

    pub fn handle_key(&mut self, code: &KeyCode, ctrl: bool, alt: bool) -> ReaderJumpOutcome {
        match code {
            KeyCode::Esc => ReaderJumpOutcome::Cancelled,
            KeyCode::Backspace => {
                self.query.pop();
                if self.query.is_empty() {
                    self.hints.clear();
                    ReaderJumpOutcome::Continue
                } else {
                    self.recompute()
                }
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                let ch_lower = ch.to_ascii_lowercase();
                if let Some(&(cand_idx, _)) = self.hints.iter().find(|&&(_, lbl)| lbl == ch_lower) {
                    return self.activate_candidate(cand_idx);
                }
                self.query.push(ch_lower);
                self.recompute()
            }
            _ => ReaderJumpOutcome::Continue,
        }
    }

    fn activate_candidate(&self, idx: usize) -> ReaderJumpOutcome {
        let Some(c) = self.candidates.get(idx) else {
            return ReaderJumpOutcome::Cancelled;
        };
        match self.dest {
            ReaderJumpDest::Link { new_tab } => ReaderJumpOutcome::ActivatedLink {
                url: c.link_url.clone().unwrap_or_default(),
                new_tab,
            },
            ReaderJumpDest::Caret {
                selection,
                extend_selection,
            } => ReaderJumpOutcome::ActivatedCaret {
                line: c.line_idx,
                col: c.start_col,
                selection,
                extend_selection,
            },
        }
    }

    /// Returns `(line_idx, pill_col, label)` for every active 1-char hint badge.
    pub fn pill_positions(&self) -> Vec<(usize, usize, char)> {
        let q = self.query.to_lowercase();
        let q_len = q.chars().count();
        self.hints
            .iter()
            .filter_map(|&(idx, lbl)| {
                let c = self.candidates.get(idx)?;
                let (_, line_idx, start_col) = c
                    .words
                    .iter()
                    .find(|(w, _, _)| w.starts_with(&q))
                    .or_else(|| c.words.first())?;
                Some((*line_idx, *start_col + q_len, lbl))
            })
            .collect()
    }

    /// Returns `(line_idx, start_col, prefix_len, word_len)` for every word
    /// matching the current non-empty query across all active candidates.
    pub fn matching_word_spans(&self) -> Vec<(usize, usize, usize, usize)> {
        let q = self.query.to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let q_len = q.chars().count();
        let mut out = Vec::new();
        for c in &self.candidates {
            for (word, line_idx, start_col) in &c.words {
                if word.starts_with(&q) {
                    out.push((*line_idx, *start_col, q_len, word.chars().count()));
                }
            }
        }
        out
    }
}

fn collect_link_candidates(
    lines: &[WrappedLine],
    links: &[ReaderLink],
    scroll: usize,
    vis_h: usize,
) -> Vec<ReaderJumpCandidate> {
    let end = (scroll + vis_h).min(lines.len());
    let mut seen: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<ReaderJumpCandidate> = Vec::new();

    for (line_idx, line) in lines.iter().enumerate().take(end).skip(scroll) {
        let chars: Vec<char> = line.text.chars().collect();
        for span in &line.links {
            let Some(link) = links.get(span.link_id) else {
                continue;
            };
            let s = span.start_col.min(chars.len());
            let e = span.end_col.min(chars.len());
            let seg: String = chars[s..e].iter().collect();
            let words = tokenize_words(&seg, line_idx, s);

            if let Some(&cand_idx) = seen.get(&span.link_id) {
                out[cand_idx].words.extend(words);
            } else {
                let cand_idx = out.len();
                seen.insert(span.link_id, cand_idx);
                let final_words = if words.is_empty() {
                    vec![(link.text.to_lowercase(), line_idx, s)]
                } else {
                    words
                };
                out.push(ReaderJumpCandidate {
                    line_idx,
                    start_col: s,
                    words: final_words,
                    link_url: Some(link.url.clone()),
                });
            }
        }
    }
    out
}

fn collect_word_candidates(
    lines: &[WrappedLine],
    scroll: usize,
    vis_h: usize,
) -> Vec<ReaderJumpCandidate> {
    let end = (scroll + vis_h).min(lines.len());
    let mut out = Vec::new();
    for (line_idx, line) in lines.iter().enumerate().take(end).skip(scroll) {
        if line.text.trim().is_empty() {
            continue;
        }
        for (word, li, col) in tokenize_words(&line.text, line_idx, 0) {
            out.push(ReaderJumpCandidate {
                line_idx: li,
                start_col: col,
                words: vec![(word, li, col)],
                link_url: None,
            });
        }
    }
    out
}

fn tokenize_words(text: &str, line_idx: usize, base_col: usize) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut start = 0usize;
    for (i, ch) in text.chars().enumerate() {
        if ch.is_alphanumeric() {
            if cur.is_empty() {
                start = i;
            }
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            out.push((std::mem::take(&mut cur), line_idx, base_col + start));
        }
    }
    if !cur.is_empty() {
        out.push((cur, line_idx, base_col + start));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::reader::markdown::{LineKind, LinkSpan};

    #[test]
    fn matching_word_spans_highlights_candidates_even_when_too_many() {
        // 30 words starting with "t" -> TooMany for 1-char hints, but all should be highlighted.
        let words: Vec<String> = (0..30).map(|i| format!("term{i}")).collect();
        let line = WrappedLine {
            text: words.join(" "),
            kind: LineKind::Normal,
            soft_wrapped: false,
            inlines: Vec::new(),
            links: Vec::new(),
        };
        let mut st = ReaderJumpState::start(
            ReaderJumpDest::Caret {
                selection: SelectionMode::None,
                extend_selection: false,
            },
            false,
            &[line],
            &[],
            0,
            10,
        );
        assert!(st.matching_word_spans().is_empty());

        st.query = "t".into();
        let _ = st.recompute();
        assert!(st.hints.is_empty(), "expected TooMany -> no hints yet");
        let spans = st.matching_word_spans();
        assert_eq!(spans.len(), 30);
        assert_eq!(spans[0], (0, 0, 1, 5)); // "term0"

        st.query = "term1".into();
        let _ = st.recompute();
        // Matches term1, term10..term19 = 11 matches -> hints appear AND spans narrow to 11.
        assert_eq!(st.matching_word_spans().len(), 11);
        assert_eq!(st.hints.len(), 11);
    }

    #[test]
    fn matching_word_spans_narrows_link_candidates() {
        let line = WrappedLine {
            text: "alpha beta".into(),
            kind: LineKind::Normal,
            soft_wrapped: false,
            inlines: Vec::new(),
            links: vec![
                LinkSpan {
                    start_col: 0,
                    end_col: 5,
                    link_id: 0,
                },
                LinkSpan {
                    start_col: 6,
                    end_col: 10,
                    link_id: 1,
                },
            ],
        };
        let links = vec![
            ReaderLink {
                text: "alpha".into(),
                url: "https://a.example".into(),
            },
            ReaderLink {
                text: "beta".into(),
                url: "https://b.example".into(),
            },
        ];
        let mut st = ReaderJumpState::start(
            ReaderJumpDest::Link { new_tab: false },
            false,
            &[line],
            &links,
            0,
            10,
        );
        assert!(st.matching_word_spans().is_empty());
        st.query = "al".into();
        assert_eq!(st.matching_word_spans(), vec![(0, 0, 2, 5)]);
    }
}
