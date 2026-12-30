//! Экономный вывод пикселей. Ratatui на каждую клетку шлёт оба цвета, даже если
//! сменился один, а у поля боя цвета — это почти весь поток. Здесь шлётся только
//! разница; картинка та же, данных примерно на треть меньше.

use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use ratatui::style::Color;
use std::io::{self, Write};

pub struct Lean<W: Write>(pub CrosstermBackend<W>);

/// Пары знаков, где чернила и фон поменялись местами.
const PAIRS: [(&str, &str); 7] =
    [("▀", "▄"), ("▌", "▐"), ("▚", "▞"), ("▘", "▟"), ("▝", "▙"), ("▖", "▜"), ("▗", "▛")];

fn inverse(symbol: &str) -> Option<&'static str> {
    PAIRS.iter().find(|(a, _)| *a == symbol).map(|(_, b)| *b)
}

/// «Пиксельная» клетка: два цвета без текста. Поле рисует только первыми из пар.
fn is_pixels(c: &Cell) -> bool {
    let plain = |c| matches!(c, Color::Rgb(..) | Color::Indexed(_));
    inverse(c.symbol()).is_some() && c.modifier.is_empty() && plain(c.fg) && plain(c.bg)
}

/// Команда смены цвета: `kind` 38 — чернила, 48 — фон.
fn paint(out: &mut Vec<u8>, kind: u8, c: Color) {
    let _ = match c {
        Color::Rgb(r, g, b) => write!(out, "\x1b[{kind};2;{r};{g};{b}m"),
        Color::Indexed(i) => write!(out, "\x1b[{kind};5;{i}m"),
        _ => Ok(()), // сюда попадают только клетки из `is_pixels`
    };
}

/// Клетки идут слева направо и сверху вниз, как их отдаёт ratatui.
fn encode(cells: &[(u16, u16, &Cell)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(cells.len() * 24);
    let (mut ink, mut back) = (None, None);
    let mut next = None;
    for &(x, y, cell) in cells {
        match next {
            Some((nx, ny)) if (nx, ny) == (x, y) => {}
            Some((nx, ny)) if ny == y && nx < x => _ = write!(out, "\x1b[{}C", x - nx),
            _ => _ = write!(out, "\x1b[{};{}H", y + 1, x + 1),
        }
        next = Some((x + 1, y));
        let (top, bottom) = (Some(cell.fg), Some(cell.bg));
        // Та же клетка рисуется и наоборот: парным знаком, поменяв цвета.
        let changes = |a, b| (a != ink) as u8 + (b != back) as u8;
        let (a, b, symbol) = match () {
            _ if top == bottom && top == ink => (ink, back, "█"),
            _ if top == bottom => (ink, bottom, " "),
            _ if changes(bottom, top) < changes(top, bottom) => {
                (bottom, top, inverse(cell.symbol()).unwrap_or(" "))
            }
            _ => (top, bottom, cell.symbol()),
        };
        if let Some(c) = a.filter(|_| a != ink) {
            paint(&mut out, 38, c);
        }
        if let Some(c) = b.filter(|_| b != back) {
            paint(&mut out, 48, c);
        }
        (ink, back) = (a, b);
        out.extend_from_slice(symbol.as_bytes());
    }
    out.extend_from_slice(b"\x1b[0m");
    out
}

impl<W: Write> Backend for Lean<W> {
    fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, content: I) -> io::Result<()> {
        let (pixels, text): (Vec<_>, Vec<_>) = content.partition(|(_, _, c)| is_pixels(c));
        self.0.draw(text.into_iter())?;
        if pixels.is_empty() {
            return Ok(());
        }
        self.0.write_all(&encode(&pixels))
    }

    // Остальное — без изменений.
    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.0.append_lines(n)
    }
    fn hide_cursor(&mut self) -> io::Result<()> {
        self.0.hide_cursor()
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        self.0.show_cursor()
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.0.get_cursor_position()
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.0.set_cursor_position(position)
    }
    fn clear(&mut self) -> io::Result<()> {
        self.0.clear()
    }
    fn clear_region(&mut self, kind: ClearType) -> io::Result<()> {
        self.0.clear_region(kind)
    }
    fn size(&self) -> io::Result<Size> {
        self.0.size()
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.0.window_size()
    }
    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Quarters = [String; 4];

    /// Четверти знака: сверху слева, сверху справа, снизу слева, снизу справа.
    fn quarters(c: char, ink: &str, back: &str) -> Quarters {
        let mask = match c {
            ' ' => 0b0000,
            '█' => 0b1111,
            '▀' => 0b0011,
            '▄' => 0b1100,
            '▌' => 0b0101,
            '▐' => 0b1010,
            '▚' => 0b1001,
            '▞' => 0b0110,
            '▘' => 0b0001,
            '▟' => 0b1110,
            '▝' => 0b0010,
            '▙' => 0b1101,
            '▖' => 0b0100,
            '▜' => 0b1011,
            '▗' => 0b1000,
            '▛' => 0b0111,
            other => panic!("{other}"),
        };
        std::array::from_fn(|i| if mask >> i & 1 == 1 { ink } else { back }.to_string())
    }

    /// Маленький терминал: какого цвета окажутся четверти знаков.
    fn show(bytes: &[u8]) -> HashMap<(u16, u16), Quarters> {
        let text = std::str::from_utf8(bytes).unwrap();
        let (mut x, mut y) = (0, 0);
        let (mut ink, mut back) = (String::new(), String::new());
        let mut screen = HashMap::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['));
                let mut args = String::new();
                let end = chars.find(|c| c.is_alphabetic() || (args.push(*c), false).1).unwrap();
                match end {
                    'C' => x += args.parse::<u16>().unwrap(),
                    'H' => {
                        let (row, col) = args.split_once(';').unwrap();
                        (x, y) = (col.parse::<u16>().unwrap() - 1, row.parse::<u16>().unwrap() - 1);
                    }
                    'm' => match args.split_once(';') {
                        Some(("38", c)) => ink = c.into(),
                        Some(("48", c)) => back = c.into(),
                        _ => (ink, back) = Default::default(),
                    },
                    other => panic!("{other}"),
                }
                continue;
            }
            screen.insert((x, y), quarters(c, &ink, &back));
            x += 1;
        }
        screen
    }

    #[test]
    fn picture_is_the_same_and_smaller() {
        let code = |c| match c {
            Color::Rgb(r, g, b) => format!("2;{r};{g};{b}"),
            Color::Indexed(i) => format!("5;{i}"),
            _ => unreachable!(),
        };
        // Мало цветов, чтобы попались все совпадения, и пропуски в строках.
        let colors = [Color::Rgb(1, 2, 3), Color::Rgb(40, 50, 60), Color::Indexed(7), Color::Rgb(9, 9, 9)];
        let mut n = 7u32;
        let mut random = |k: u32| {
            n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (n >> 16) % k
        };
        let mut cells = vec![];
        for y in 0..30 {
            for x in 0..60 {
                if random(5) > 0 {
                    let mut c = Cell::new(PAIRS[random(7) as usize].0);
                    (c.fg, c.bg) = (colors[random(4) as usize], colors[random(4) as usize]);
                    cells.push((x, y, c));
                }
            }
        }
        let refs: Vec<_> = cells.iter().map(|(x, y, c)| (*x, *y, c)).collect();
        let bytes = encode(&refs);
        let expected = cells
            .iter()
            .map(|(x, y, c)| {
                let symbol = c.symbol().chars().next().unwrap();
                ((*x, *y), quarters(symbol, &code(c.fg), &code(c.bg)))
            })
            .collect();
        assert_eq!(show(&bytes), expected);

        let (mut plain, mut lean) = (vec![], vec![]);
        CrosstermBackend::new(&mut plain).draw(refs.iter().copied()).unwrap();
        Lean(CrosstermBackend::new(&mut lean)).draw(refs.into_iter()).unwrap();
        assert!(lean.len() * 10 < plain.len() * 8, "{} и {}", lean.len(), plain.len());
    }
}
