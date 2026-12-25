use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::input::mode::{Mode, SelectionMode};
use crate::ui::prompt::PromptState;
use crate::ui::sanitize;

const SPINNER: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub struct TopBarInfo<'a> {
    pub title: &'a str,
    pub url: &'a str,
    pub loading: bool,
    pub spinner_tick: usize,
    pub zoom_pct: u16,
    pub tab_index: usize,
    pub tab_count: usize,
}

pub struct BottomBarInfo<'a> {
    pub mode: Mode,
    pub selection: SelectionMode,
    pub pending_keys: &'a str,
    pub prompt: Option<&'a PromptState>,
    pub right_info: &'a str,
}

pub struct PerfBarInfo<'a> {
    pub format_label: &'a str,
    pub format_is_jpeg: bool,
    pub format_suffix: &'a str,
    pub fps: usize,
    pub render_dpr: f64,
    pub every_nth_frame: u8,
    pub is_idle: bool,
    pub layers: Option<PerfLayerInfo<'a>>,
}

#[derive(Clone, Copy)]
pub struct PerfLayerInfo<'a> {
    pub mode: &'a str,
    pub placed_count: usize,
    pub kept_pct: u8,
    pub shifted_pct: u8,
    pub replaced_pct: u8,
}

pub fn render_top_bar(frame: &mut Frame, area: Rect, info: &TopBarInfo<'_>) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let bar_bg = Color::Rgb(30, 34, 42);
    let title = sanitize(info.title);
    let url = sanitize(info.url);

    let mut right = String::new();
    if info.zoom_pct != 100 {
        right.push_str(&format!(" {}% ", info.zoom_pct));
    }
    right.push_str(&format!(
        " [{}/{}] ",
        info.tab_index + 1,
        info.tab_count.max(1)
    ));

    let spinner_prefix = if info.loading {
        format!("{} ", SPINNER[info.spinner_tick % SPINNER.len()])
    } else {
        " ".to_string()
    };

    let left_raw = if title.is_empty() {
        format!("{spinner_prefix}{url}")
    } else {
        format!("{spinner_prefix}{title} — {url}")
    };

    let width = area.width as usize;
    let right_len = right.chars().count();
    let max_left = width.saturating_sub(right_len);
    let left = truncate_chars(&left_raw, max_left);
    let pad = width.saturating_sub(left.chars().count() + right_len);

    let line = Line::from(vec![
        Span::styled(
            left,
            Style::default().fg(Color::Rgb(220, 224, 232)).bg(bar_bg),
        ),
        Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)),
        Span::styled(
            right,
            Style::default().fg(Color::Rgb(140, 160, 190)).bg(bar_bg),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

pub fn render_bottom_bar(frame: &mut Frame, area: Rect, info: &BottomBarInfo<'_>) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let bar_bg = Color::Rgb(24, 27, 34);
    let width = area.width as usize;

    if let Some(prompt) = info.prompt {
        let prefix = prompt.prefix();
        let text = format!("{prefix}{}", prompt.text);
        let clipped = truncate_chars(&text, width);
        let pad = width.saturating_sub(clipped.chars().count());
        let line = Line::from(vec![
            Span::styled(clipped, Style::default().fg(Color::White).bg(bar_bg)),
            Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        let cursor_x = area.x
            + (prefix.chars().count() + prompt.cursor_chars()).min(width.saturating_sub(1)) as u16;
        frame.set_cursor_position((cursor_x, area.y));
        return;
    }

    let (badge_text, badge_bg) = match (info.mode, info.selection) {
        (Mode::Normal, _) => (" NORMAL ", Color::Rgb(45, 110, 210)),
        (Mode::Pointer, SelectionMode::None) => (" POINTER ", Color::Rgb(130, 110, 215)),
        (Mode::Pointer, SelectionMode::Char) => (" POINTER · VISUAL ", Color::Rgb(165, 65, 195)),
        (Mode::Pointer, SelectionMode::Line) => (" POINTER · V-LINE ", Color::Rgb(165, 65, 195)),
        (Mode::Caret, SelectionMode::None) => (" CARET ", Color::Rgb(45, 175, 195)),
        (Mode::Caret, SelectionMode::Char) => (" VISUAL ", Color::Rgb(165, 65, 195)),
        (Mode::Caret, SelectionMode::Line) => (" V-LINE ", Color::Rgb(165, 65, 195)),
        (Mode::Hints, _) => (" HINTS ", Color::Rgb(210, 165, 35)),
        (Mode::Jump, _) => (" JUMP ", Color::Rgb(220, 125, 40)),
        (Mode::Insert, _) => (" INSERT ", Color::Rgb(45, 160, 85)),
        (Mode::Browser, _) => (" BROWSER ", Color::Rgb(200, 55, 65)),
    };

    let mid = if info.pending_keys.is_empty() {
        String::new()
    } else {
        format!("  {}", info.pending_keys)
    };
    let right = format!(" {} ", sanitize(info.right_info));

    let badge_len = badge_text.chars().count();
    let mid_len = mid.chars().count();
    let right_len = right.chars().count();
    let used = badge_len + mid_len + right_len;
    let pad = width.saturating_sub(used);

    let line = Line::from(vec![
        Span::styled(
            badge_text,
            Style::default()
                .fg(Color::Black)
                .bg(badge_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            mid,
            Style::default().fg(Color::Rgb(230, 210, 120)).bg(bar_bg),
        ),
        Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)),
        Span::styled(
            right,
            Style::default().fg(Color::Rgb(180, 190, 205)).bg(bar_bg),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn perf_fps_color(fps: usize) -> Color {
    if fps == 0 {
        Color::Rgb(120, 128, 142)
    } else if fps >= 15 {
        Color::Rgb(120, 210, 130)
    } else {
        Color::Rgb(230, 175, 85)
    }
}

fn build_perf_layer_spans(
    layers: Option<PerfLayerInfo<'_>>,
    is_idle: bool,
    compact: bool,
    bar_bg: Color,
    sep_style: Style,
    dim_style: Style,
) -> (Vec<Span<'static>>, String) {
    let Some(l) = layers else {
        let label = if compact {
            "idle"
        } else {
            "idle (no frame yet)"
        };
        return (
            vec![
                Span::styled(" │ ", sep_style),
                Span::styled(label.to_string(), dim_style),
            ],
            String::new(),
        );
    };
    let repl_color = if l.replaced_pct >= 50 {
        Color::Rgb(235, 115, 105)
    } else {
        Color::Rgb(230, 175, 85)
    };
    let mut ls = vec![Span::styled(" │ ", sep_style)];
    if is_idle && !compact {
        ls.push(Span::styled("idle (", dim_style));
    }
    let (k_lbl, s_lbl, r_lbl) = if compact {
        (
            format!("k{}%", l.kept_pct),
            format!(" s{}%", l.shifted_pct),
            format!(" r{}%", l.replaced_pct),
        )
    } else {
        (
            format!("keep {:>3}%", l.kept_pct),
            format!(" shift {:>3}%", l.shifted_pct),
            format!(" repl {:>3}%", l.replaced_pct),
        )
    };
    ls.push(Span::styled(
        k_lbl,
        Style::default().fg(Color::Rgb(120, 210, 130)).bg(bar_bg),
    ));
    ls.push(Span::styled(
        s_lbl,
        Style::default().fg(Color::Rgb(115, 195, 225)).bg(bar_bg),
    ));
    ls.push(Span::styled(
        r_lbl,
        Style::default().fg(repl_color).bg(bar_bg),
    ));
    if is_idle && !compact {
        ls.push(Span::styled(")", dim_style));
    }
    (ls, format!(" │ {} {}p", l.mode, l.placed_count))
}

fn spans_len(spans: &[Span<'_>]) -> usize {
    spans.iter().map(|s| s.content.chars().count()).sum()
}

pub fn render_perf_bar(frame: &mut Frame, area: Rect, info: &PerfBarInfo<'_>) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let bar_bg = Color::Rgb(20, 23, 29);
    let sep_style = Style::default().fg(Color::Rgb(85, 92, 108)).bg(bar_bg);
    let dim_style = Style::default().fg(Color::Rgb(130, 140, 158)).bg(bar_bg);
    let fmt_color = if info.format_is_jpeg {
        Color::Rgb(230, 175, 85)
    } else {
        Color::Rgb(115, 195, 225)
    };

    let mut spans: Vec<Span<'_>> = vec![Span::styled(
        format!(" {}", info.format_label),
        Style::default()
            .fg(fmt_color)
            .bg(bar_bg)
            .add_modifier(Modifier::BOLD),
    )];
    if !info.format_suffix.is_empty() {
        spans.push(Span::styled(format!(" {}", info.format_suffix), dim_style));
    }
    spans.push(Span::styled(" │ ", sep_style));
    spans.push(Span::styled(
        format!("{:>2} fps", info.fps),
        Style::default().fg(perf_fps_color(info.fps)).bg(bar_bg),
    ));

    let width = area.width as usize;
    let base_len = spans_len(&spans);
    let tier_text = format!(
        " │ {:.1}x 1/{}",
        info.render_dpr,
        info.every_nth_frame.max(1)
    );
    let tier_len = tier_text.chars().count();

    let (full_layers, comp_text) = build_perf_layer_spans(
        info.layers,
        info.is_idle,
        false,
        bar_bg,
        sep_style,
        dim_style,
    );
    let full_layer_len = spans_len(&full_layers);
    let comp_len = comp_text.chars().count();

    if base_len + full_layer_len <= width {
        let show_tier = base_len + tier_len + full_layer_len <= width;
        let used_with_tier = base_len + if show_tier { tier_len } else { 0 } + full_layer_len;
        let show_comp = !comp_text.is_empty() && used_with_tier + comp_len <= width;
        if show_tier {
            spans.push(Span::styled(tier_text, dim_style));
        }
        spans.extend(full_layers);
        if show_comp {
            spans.push(Span::styled(comp_text, dim_style));
        }
    } else {
        let (compact_layers, _) = build_perf_layer_spans(
            info.layers,
            info.is_idle,
            true,
            bar_bg,
            sep_style,
            dim_style,
        );
        if base_len + spans_len(&compact_layers) <= width {
            spans.extend(compact_layers);
        }
    }

    let used = spans_len(&spans);
    if used < width {
        spans.push(Span::styled(
            " ".repeat(width - used),
            Style::default().bg(bar_bg),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render_perf_to_string(width: u16, info: &PerfBarInfo<'_>) -> String {
        let backend = TestBackend::new(width, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_perf_bar(frame, Rect::new(0, 0, width, 1), info);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..width)
            .map(|x| buf[(x, 0)].symbol())
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn render_perf_bar_adapts_to_terminal_width() {
        let info = PerfBarInfo {
            format_label: "JPG 85%",
            format_is_jpeg: true,
            format_suffix: "auto",
            fps: 24,
            render_dpr: 1.5,
            every_nth_frame: 1,
            is_idle: false,
            layers: Some(PerfLayerInfo {
                mode: "delta",
                placed_count: 12,
                kept_pct: 18,
                shifted_pct: 64,
                replaced_pct: 18,
            }),
        };

        let wide = render_perf_to_string(100, &info);
        assert!(wide.contains("JPG 85% auto"));
        assert!(wide.contains("24 fps"));
        assert!(wide.contains("1.5x 1/1"));
        assert!(wide.contains("keep  18% shift  64% repl  18%"));
        assert!(wide.contains("delta 12p"));

        let med = render_perf_to_string(60, &info);
        assert!(med.contains("JPG 85% auto"));
        assert!(med.contains("24 fps"));
        assert!(med.contains("keep  18% shift  64% repl  18%"));
        assert!(!med.contains("delta 12p"));

        let narrow = render_perf_to_string(40, &info);
        assert!(narrow.contains("JPG 85% auto"));
        assert!(narrow.contains("24 fps"));
        assert!(narrow.contains("k18% s64% r18%"));

        let tiny = render_perf_to_string(28, &info);
        assert!(tiny.contains("JPG 85% auto"));
        assert!(tiny.contains("24 fps"));
        assert!(!tiny.contains("k18%"));
    }
}
