//! Знаки из 2×4 точек (Unicode 16, «octants»): точек вдвое больше, чем в
//! четвертинках. Их рисует не каждый терминал, поэтому включаются по списку.

use std::collections::HashMap;
use std::sync::LazyLock;

/// Сочетания, которых нет в блоке U+1CD00: они есть среди старых знаков или
/// получаются из обратных, если поменять цвета местами.
const ELSEWHERE: [(u8, &str); 26] = [
    (0, " "),
    (1, ""),
    (2, ""),
    (3, ""),
    (5, "▘"),
    (10, "▝"),
    (15, "▀"),
    (20, ""),
    (40, ""),
    (63, ""),
    (64, ""),
    (80, "▖"),
    (85, "▌"),
    (90, "▞"),
    (95, "▛"),
    (128, ""),
    (160, "▗"),
    (165, "▚"),
    (170, "▐"),
    (175, "▜"),
    (192, "▂"),
    (240, "▄"),
    (245, "▙"),
    (250, "▟"),
    (252, "▆"),
    (255, "█"),
];

struct Table {
    symbols: Vec<String>,
    masks: HashMap<String, u8>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let mut code = 0x1CD00;
    let symbols: Vec<String> = (0..=255u8)
        .map(|mask| match ELSEWHERE.iter().find(|e| e.0 == mask) {
            Some((_, s)) => s.to_string(),
            None => {
                code += 1;
                char::from_u32(code - 1).unwrap().to_string()
            }
        })
        .collect();
    let named = symbols.iter().enumerate().filter(|(_, s)| !s.is_empty());
    let masks = named.map(|(m, s)| (s.clone(), m as u8)).collect();
    Table { symbols, masks }
});

/// Знак, у которого чернилами закрашены точки `mask`: бит 0 — слева сверху,
/// бит 1 — справа от неё, дальше построчно вниз.
pub fn symbol(mask: u8) -> Option<&'static str> {
    Some(TABLE.symbols[mask as usize].as_str()).filter(|s| !s.is_empty())
}

/// Тот же рисунок, но чернила и фон поменялись местами. `Err` — такого знака
/// нет, `None` — это вообще не точки.
pub fn inverse(s: &str) -> Option<Result<&'static str, ()>> {
    // Буквы и рамки сюда попадают постоянно: их отсеиваем до поиска.
    let first = s.chars().next().filter(|c| *c >= '▀')?;
    let ours = ('▀'..='▟').contains(&first) || (0x1CD00..=0x1CDE5).contains(&(first as u32));
    let mask = TABLE.masks.get(s).filter(|_| ours)?;
    Some(symbol(!mask).ok_or(()))
}

/// Терминалы, которые рисуют эти знаки сами, без шрифта.
pub fn supported() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    set("KITTY_WINDOW_ID") || set("KITTY_PID") || std::env::var("TERM").is_ok_and(|t| t == "xterm-kitty")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_can_be_shown() {
        assert_eq!(symbol(0b100), Some("\u{1CD00}"), "только третья точка");
        assert_eq!(symbol(0b1111_1110), Some("\u{1CDE5}"), "все, кроме первой");
        for mask in 0..=255u8 {
            assert!(symbol(mask).is_some() || symbol(!mask).is_some(), "{mask}");
            if let Some(s) = symbol(mask).filter(|_| mask > 0) {
                assert_eq!(inverse(s), Some(symbol(!mask).ok_or(())), "{mask}");
            }
        }
        assert_eq!((inverse("А"), inverse("♥"), inverse("─")), (None, None, None));
    }
}
