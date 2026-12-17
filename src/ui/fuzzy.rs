/// Built-in subsequence fuzzy scorer returning `(score, matched_char_indices)`.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let q_chars: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();
    let c_chars: Vec<char> = candidate.chars().collect();
    let c_lower: Vec<char> = c_chars.iter().map(|c| c.to_ascii_lowercase()).collect();

    let mut best: Option<(i32, Vec<usize>)> = None;
    for start in 0..c_lower.len() {
        if c_lower[start] != q_chars[0] {
            continue;
        }
        if let Some((score, indices)) = score_from_start(&q_chars, &c_chars, &c_lower, start) {
            if best.as_ref().map(|(bs, _)| score > *bs).unwrap_or(true) {
                best = Some((score, indices));
            }
        }
    }
    best
}

fn score_from_start(
    q_chars: &[char],
    c_chars: &[char],
    c_lower: &[char],
    start: usize,
) -> Option<(i32, Vec<usize>)> {
    let mut qi = 0usize;
    let mut indices = Vec::with_capacity(q_chars.len());
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_lower.iter().enumerate().skip(start) {
        if qi >= q_chars.len() || ch != q_chars[qi] {
            continue;
        }
        indices.push(ci);
        score += 10 + char_boundary_bonus(c_chars, ci) + gap_bonus(prev_match, ci);
        prev_match = Some(ci);
        qi += 1;
    }

    if qi == q_chars.len() {
        Some((score - (c_chars.len() as i32) / 8, indices))
    } else {
        None
    }
}

fn char_boundary_bonus(c_chars: &[char], ci: usize) -> i32 {
    if ci == 0 {
        return 12;
    }
    let prev = c_chars[ci - 1];
    if !prev.is_alphanumeric() {
        8
    } else if c_chars[ci].is_uppercase() && prev.is_lowercase() {
        6
    } else {
        0
    }
}

fn gap_bonus(prev_match: Option<usize>, ci: usize) -> i32 {
    let Some(pm) = prev_match else {
        return 0;
    };
    if ci == pm + 1 {
        20
    } else {
        -((ci - pm - 1) as i32).min(10)
    }
}

pub fn score_title_and_url(query: &str, title: &str, url: &str) -> Option<(i32, Vec<usize>)> {
    let t_match = fuzzy_match(query, title);
    let u_match = fuzzy_match(query, url);
    match (t_match, u_match) {
        (Some((ts, ti)), Some((us, _))) => Some(((ts + 25).max(us), ti)),
        (Some((ts, ti)), None) => Some((ts + 25, ti)),
        (None, Some((us, _))) => Some((us, Vec::new())),
        (None, None) => None,
    }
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
}
