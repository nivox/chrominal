use std::io;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use ratatui::style::{Color, Modifier};

pub struct AnsiBackend {
    pub buf: Vec<u8>,
    size: Size,
    pixel_size: Size,
    cursor: Position,
    cursor_visible: bool,
}

impl AnsiBackend {
    pub fn new(cols: u16, rows: u16, width_px: u16, height_px: u16) -> Self {
        Self {
            buf: Vec::with_capacity(8192),
            size: Size::new(cols, rows),
            pixel_size: Size::new(width_px, height_px),
            cursor: Position::new(0, 0),
            cursor_visible: false,
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16, width_px: u16, height_px: u16) {
        self.size = Size::new(cols, rows);
        self.pixel_size = Size::new(width_px, height_px);
    }

    pub fn take_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }
}

impl Backend for AnsiBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut last_pos: Option<(u16, u16)> = None;
        let mut cur_fg = Color::Reset;
        let mut cur_bg = Color::Reset;
        let mut cur_mod = Modifier::empty();

        self.buf.extend_from_slice(b"\x1b[0m");

        for (x, y, cell) in content {
            let need_move = match last_pos {
                Some((lx, ly)) => ly != y || lx.saturating_add(1) != x,
                None => true,
            };
            if need_move {
                self.buf
                    .extend_from_slice(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
            }

            if cell.modifier != cur_mod || cell.fg != cur_fg || cell.bg != cur_bg {
                write_sgr(&mut self.buf, cell.fg, cell.bg, cell.modifier);
                cur_fg = cell.fg;
                cur_bg = cell.bg;
                cur_mod = cell.modifier;
            }

            self.buf.extend_from_slice(cell.symbol().as_bytes());
            last_pos = Some((x, y));
        }

        self.buf.extend_from_slice(b"\x1b[0m");
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.cursor_visible = false;
        self.buf.extend_from_slice(b"\x1b[?25l");
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.cursor_visible = true;
        self.buf.extend_from_slice(b"\x1b[?25h");
        Ok(())
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        let pos = position.into();
        self.cursor = pos;
        self.buf
            .extend_from_slice(format!("\x1b[{};{}H", pos.y + 1, pos.x + 1).as_bytes());
        Ok(())
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.buf.extend_from_slice(b"\x1b[0m\x1b[2J\x1b[H");
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        match clear_type {
            ClearType::All => self.clear(),
            ClearType::AfterCursor => {
                self.buf.extend_from_slice(b"\x1b[0J");
                Ok(())
            }
            ClearType::BeforeCursor => {
                self.buf.extend_from_slice(b"\x1b[1J");
                Ok(())
            }
            ClearType::CurrentLine => {
                self.buf.extend_from_slice(b"\x1b[2K");
                Ok(())
            }
            ClearType::UntilNewLine => {
                self.buf.extend_from_slice(b"\x1b[0K");
                Ok(())
            }
        }
    }

    fn size(&self) -> Result<Size, Self::Error> {
        Ok(self.size)
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        Ok(WindowSize {
            columns_rows: self.size,
            pixels: self.pixel_size,
        })
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn write_sgr(out: &mut Vec<u8>, fg: Color, bg: Color, modifier: Modifier) {
    out.extend_from_slice(b"\x1b[0");
    if modifier.contains(Modifier::BOLD) {
        out.extend_from_slice(b";1");
    }
    if modifier.contains(Modifier::DIM) {
        out.extend_from_slice(b";2");
    }
    if modifier.contains(Modifier::ITALIC) {
        out.extend_from_slice(b";3");
    }
    if modifier.contains(Modifier::UNDERLINED) {
        out.extend_from_slice(b";4");
    }
    if modifier.contains(Modifier::REVERSED) {
        out.extend_from_slice(b";7");
    }
    write_color(out, fg, true);
    write_color(out, bg, false);
    out.push(b'm');
}

fn write_color(out: &mut Vec<u8>, color: Color, is_fg: bool) {
    let base = if is_fg { 30 } else { 40 };
    let bright = if is_fg { 90 } else { 100 };
    match color {
        Color::Reset => {}
        Color::Black => out.extend_from_slice(format!(";{}", base).as_bytes()),
        Color::Red => out.extend_from_slice(format!(";{}", base + 1).as_bytes()),
        Color::Green => out.extend_from_slice(format!(";{}", base + 2).as_bytes()),
        Color::Yellow => out.extend_from_slice(format!(";{}", base + 3).as_bytes()),
        Color::Blue => out.extend_from_slice(format!(";{}", base + 4).as_bytes()),
        Color::Magenta => out.extend_from_slice(format!(";{}", base + 5).as_bytes()),
        Color::Cyan => out.extend_from_slice(format!(";{}", base + 6).as_bytes()),
        Color::Gray => out.extend_from_slice(format!(";{}", base + 7).as_bytes()),
        Color::DarkGray => out.extend_from_slice(format!(";{}", bright).as_bytes()),
        Color::LightRed => out.extend_from_slice(format!(";{}", bright + 1).as_bytes()),
        Color::LightGreen => out.extend_from_slice(format!(";{}", bright + 2).as_bytes()),
        Color::LightYellow => out.extend_from_slice(format!(";{}", bright + 3).as_bytes()),
        Color::LightBlue => out.extend_from_slice(format!(";{}", bright + 4).as_bytes()),
        Color::LightMagenta => out.extend_from_slice(format!(";{}", bright + 5).as_bytes()),
        Color::LightCyan => out.extend_from_slice(format!(";{}", bright + 6).as_bytes()),
        Color::White => out.extend_from_slice(format!(";{}", bright + 7).as_bytes()),
        Color::Indexed(idx) => {
            let prefix = if is_fg { 38 } else { 48 };
            out.extend_from_slice(format!(";{prefix};5;{idx}").as_bytes());
        }
        Color::Rgb(r, g, b) => {
            let prefix = if is_fg { 38 } else { 48 };
            out.extend_from_slice(format!(";{prefix};2;{r};{g};{b}").as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Style;
    use ratatui::widgets::Paragraph;
    use ratatui::Terminal;

    #[test]
    fn draws_cells_into_ansi_buffer() {
        let backend = AnsiBackend::new(20, 2, 160, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                let p = Paragraph::new("NORMAL")
                    .style(Style::default().fg(Color::White).bg(Color::Blue));
                f.render_widget(p, f.area());
            })
            .unwrap();
        let bytes = terminal.backend_mut().take_bytes();
        let s = String::from_utf8_lossy(&bytes);
        assert!(s.contains("NORMAL"));
        assert!(s.contains("\x1b[1;1H"));
    }
}
