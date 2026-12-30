//! Контрольные точки: круги на поле, пометки на мини-карте, строка состояния.

use crate::world::{color, mix, Canvas, Rgb, BLUE, RED};
use protocol::*;
use ratatui::style::Stylize;
use ratatui::text::Span;

/// Ничья точка.
pub const FREE: Rgb = [205, 208, 225];
pub const ALARM: Rgb = [255, 214, 90];
const LETTERS: [&str; MAX_POINTS] = ["A", "B", "C", "D", "E"];
/// Те же буквы 3×5 для поля.
pub const FONT: [[u8; 5]; MAX_POINTS] = [
    [0b010, 0b101, 0b111, 0b101, 0b101],
    [0b110, 0b101, 0b110, 0b101, 0b110],
    [0b011, 0b100, 0b100, 0b100, 0b011],
    [0b110, 0b101, 0b101, 0b101, 0b110],
    [0b111, 0b100, 0b110, 0b100, 0b111],
];

pub fn letter(i: usize) -> &'static str {
    LETTERS.get(i).copied().unwrap_or("?")
}

pub fn team_color(t: Team) -> Rgb {
    match t {
        Team::Solo => FREE,
        Team::Red => RED,
        Team::Blue => BLUE,
    }
}

/// Чей прогресс накоплен в точке и какая доля круга заполнена.
pub fn fill(p: &PointView) -> (Rgb, f32) {
    let team = if p.progress < 0 { Team::Red } else { Team::Blue };
    (team_color(team), p.progress.unsigned_abs().min(100) as f32 / 100.0)
}

/// Круги на поле. Холст — в целых пикселях карты, до плавного сдвига.
pub fn draw(c: &mut Canvas, points: &[PointView], tick: u32) {
    let k = c.ts as f32 / TILE as f32;
    let r = POINT_RADIUS as f32 * k;
    for (i, p) in points.iter().enumerate() {
        // Координаты приходят в половинах пикселя мира.
        let at = |v: i16| (v as f32 / 2.0 + 0.5) * k - 0.5;
        let (cx, cy) = (at(p.x2), at(p.y2));
        let (progress, part) = fill(p);
        let base = team_color(p.owner);
        let blink = p.contested && tick / 6 % 2 == 0;
        for y in (cy - r) as i32 - 1..=(cy + r) as i32 + 1 {
            for x in (cx - r) as i32 - 1..=(cx + r) as i32 + 1 {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                let d = dx.hypot(dy);
                if d > r + 0.3 {
                    continue;
                }
                if d <= r - 1.2 {
                    c.blend(x, y, base, if p.owner == Team::Solo { 0.07 } else { 0.16 });
                    continue;
                }
                // Кольцо заполняется по часовой стрелке, начиная сверху.
                let turn = dx.atan2(-dy) / std::f32::consts::TAU;
                let done = turn.rem_euclid(1.0) < part;
                let col = if blink {
                    ALARM
                } else if done {
                    progress
                } else {
                    mix(FREE, [90, 92, 110], 0.6)
                };
                c.blend(x, y, col, if done || blink { 0.85 } else { 0.5 });
            }
        }
        let (x0, y0) = (cx.round() as i32 - 1, cy.round() as i32 - 2);
        for (row, bits) in FONT.get(i).into_iter().flatten().enumerate() {
            for col in (0..3).filter(|col| bits >> (2 - col) & 1 == 1) {
                c.blend(x0 + col, y0 + row as i32, mix(base, [255; 3], 0.35), 0.75);
            }
        }
    }
}

/// Крестик в пикселе (x, y) уменьшенной карты.
pub fn cross(x: i32, y: i32) -> [(i32, i32); 5] {
    [(x, y), (x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
}

/// Точки на мини-карте; `k` — клеток на пиксель.
pub fn minimap(c: &mut Canvas, points: &[PointView], k: f32, tick: u32) {
    for p in points {
        let at = |v: i16| (v as f32 / (2.0 * TILE as f32 * k)) as i32;
        let alarm = p.contested && tick / 6 % 2 == 0;
        let col = if alarm { ALARM } else { team_color(p.owner) };
        for (x, y) in cross(at(p.x2), at(p.y2)) {
            c.blend(x, y, col, 0.9);
        }
    }
}

/// Состояние точек для верхней строки: буква на цвете владельца, столбик
/// прогресса на цвете того, чей он, стрелка и — если есть место — расстояние.
pub fn bar(s: &Snapshot, arrow: impl Fn(i32, i32) -> &'static str, wide: bool) -> Vec<Span<'static>> {
    let mut spans = vec![];
    for (i, p) in s.points.iter().enumerate() {
        let label = Span::from(format!(" {} ", letter(i))).bold();
        spans.push(label.fg(color([18, 18, 26])).bg(color(team_color(p.owner))));
        let (col, part) = fill(p);
        let level = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][((part * 8.0) as usize).min(7)];
        spans.push(match () {
            _ if p.contested => Span::from("!").bold().fg(color(ALARM)),
            // Взята целиком — столбик слился бы с буквой.
            _ if p.owner != Team::Solo && part == 1.0 => " ".into(),
            _ if p.progress == 0 => Span::from("▁").fg(color([80, 84, 104])),
            _ => Span::from(level).fg(color(col)),
        });
        let (dx, dy) = ((p.x2 / 2 - s.you.cam_x) as i32, (p.y2 / 2 - s.you.cam_y) as i32);
        let inside = dx * dx + dy * dy <= POINT_RADIUS * POINT_RADIUS;
        let way = if inside { "•" } else { arrow(dx, dy) };
        let far = if wide { format!("{:<3}", (dx.abs() + dy.abs()) / TILE) } else { " ".into() };
        spans.push(Span::from(format!("{way}{far}")).fg(color(mix(team_color(p.owner), [255; 3], 0.3))));
    }
    spans
}
