use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Reusable fuzzy matcher backed by `nucleo-matcher`.
///
/// Reuses internal scratch buffers across candidates so filtering large picker
/// lists avoids per-item allocations.
pub struct FuzzyMatcher {
    matcher: Matcher,
    buf: Vec<char>,
    indices: Vec<u32>,
}

impl Default for FuzzyMatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl FuzzyMatcher {
    pub fn new() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
            indices: Vec::new(),
        }
    }

    pub fn match_text(&mut self, query: &str, candidate: &str) -> Option<(i32, Vec<usize>)> {
        if query.is_empty() {
            return Some((0, Vec::new()));
        }
        let pattern = Pattern::new(
            query,
            CaseMatching::Smart,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        self.buf.clear();
        self.indices.clear();
        let haystack = Utf32Str::new(candidate, &mut self.buf);
        let score = pattern.indices(haystack, &mut self.matcher, &mut self.indices)?;
        self.indices.sort_unstable();
        self.indices.dedup();
        let idx = self.indices.iter().map(|&i| i as usize).collect();
        Some((score as i32, idx))
    }

    pub fn score_title_and_url(
        &mut self,
        query: &str,
        title: &str,
        url: &str,
    ) -> Option<(i32, Vec<usize>)> {
        let t_match = self.match_text(query, title);
        let u_match = self.match_text(query, url);
        match (t_match, u_match) {
            (Some((ts, ti)), Some((us, _))) => Some(((ts + 25).max(us), ti)),
            (Some((ts, ti)), None) => Some((ts + 25, ti)),
            (None, Some((us, _))) => Some((us, Vec::new())),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<(i32, Vec<usize>)> {
    FuzzyMatcher::new().match_text(query, candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_consecutive_and_word_boundary_higher() {
        let (s_good, idx) = fuzzy_match("docs", "Rust std::io docs").unwrap();
        let (s_spread, _) = fuzzy_match("docs", "d_o_c_u_m_e_n_t_s").unwrap();
        assert!(s_good > s_spread);
        assert_eq!(idx, vec![13, 14, 15, 16]);
        assert!(fuzzy_match("xyz", "Rust docs").is_none());
    }

    #[test]
    fn supports_case_insensitive_and_unicode_matching() {
        assert!(fuzzy_match("cafe", "Café Guide").is_some());
        assert!(fuzzy_match("rust", "RUST Book").is_some());
    }
}
