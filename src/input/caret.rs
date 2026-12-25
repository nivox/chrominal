#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretDir {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretUnit {
    Character,
    Word,
    Line,
    LineBoundary,
    ParagraphBoundary,
}

/// Parses a caret motion argument into `(direction, unit, uses_count)`.
pub fn parse_caret_motion(arg: &str) -> Option<(CaretDir, CaretUnit, bool)> {
    match arg {
        "char-left" => Some((CaretDir::Backward, CaretUnit::Character, true)),
        "char-right" => Some((CaretDir::Forward, CaretUnit::Character, true)),
        "line-up" => Some((CaretDir::Backward, CaretUnit::Line, true)),
        "line-down" => Some((CaretDir::Forward, CaretUnit::Line, true)),
        "word-forward" => Some((CaretDir::Forward, CaretUnit::Word, true)),
        "word-backward" => Some((CaretDir::Backward, CaretUnit::Word, true)),
        "line-start" => Some((CaretDir::Backward, CaretUnit::LineBoundary, false)),
        "line-end" => Some((CaretDir::Forward, CaretUnit::LineBoundary, false)),
        "para-prev" => Some((CaretDir::Backward, CaretUnit::ParagraphBoundary, true)),
        "para-next" => Some((CaretDir::Forward, CaretUnit::ParagraphBoundary, true)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_caret_motions() {
        assert_eq!(
            parse_caret_motion("char-left"),
            Some((CaretDir::Backward, CaretUnit::Character, true))
        );
        assert_eq!(
            parse_caret_motion("word-forward"),
            Some((CaretDir::Forward, CaretUnit::Word, true))
        );
        assert_eq!(
            parse_caret_motion("line-start"),
            Some((CaretDir::Backward, CaretUnit::LineBoundary, false))
        );
        assert_eq!(parse_caret_motion("invalid"), None);
    }
}
