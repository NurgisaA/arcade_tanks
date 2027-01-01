//! Уменьшенные карты: общая основа мини-карты и превью в лобби.

use crate::points;
use crate::world::{color, Rgb, BLUE, RED};
use protocol::motion::Ground;
use protocol::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

const FLOOR: Rgb = [38, 38, 50];
/// Высота: светлее пола, но не так, как сталь.
const HIGH: Rgb = [84, 80, 104];
/// То, что на карте важно найти, видно и в уменьшенном виде.
const PORTAL: Rgb = [220, 90, 240];
const REPAIR: Rgb = [90, 220, 120];
/// Кирпич, сталь, вода, кусты.
const KINDS: [Rgb; 4] = [[150, 78, 48], [150, 158, 174], [36, 90, 180], [44, 104, 48]];

/// Клеток карты на один пиксель при вписывании в `cols` × `rows` знаков.
pub fn scale(map: &MapData, cols: u16, rows: u16) -> f32 {
    let (kx, ky) = (map.w as f32 / cols.max(1) as f32, map.h as f32 / (rows.max(1) * 2) as f32);
    kx.max(ky).max(1.0)
}

/// Сколько строк займёт карта.
pub fn rows(map: &MapData, cols: u16, max_rows: u16) -> u16 {
    (map.h as f32 / scale(map, cols, max_rows) / 2.0).ceil() as u16
}

/// Ширина, высота и пиксели уменьшенной карты. Пиксель берёт самый частый вид
/// препятствия, если препятствия занимают хотя бы 40% его площади.
pub fn shrink(map: &MapData, k: f32) -> (i32, i32, Vec<Rgb>) {
    let (w, h) = ((map.w as f32 / k).ceil() as i32, (map.h as f32 / k).ceil() as i32);
    let span = |p: i32, size: u16| {
        let from = ((p as f32 * k) as usize).min(size as usize - 1);
        from..(((p + 1) as f32 * k) as usize).clamp(from + 1, size as usize)
    };
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (mut count, mut total, mut high, mut mark) = ([0; 4], 0, 0, None);
            for ty in span(y, map.h) {
                for tx in span(x, map.w) {
                    total += 1;
                    high += map.high(tx as i32, ty as i32) as i32;
                    match map.tiles[ty * map.w as usize + tx] {
                        Tile::Floor | Tile::Road | Tile::Mud | Tile::Ramp => {}
                        // Мост и туннель сверху — такая же высота.
                        Tile::Bridge | Tile::Tunnel => high += 1,
                        Tile::Repair => mark = Some(REPAIR),
                        Tile::PortalA | Tile::PortalB | Tile::PortalC => mark = Some(PORTAL),
                        Tile::Brick | Tile::CrackedBrick | Tile::Barrel => count[0] += 1,
                        Tile::Steel | Tile::Heavy => count[1] += 1,
                        Tile::Water => count[2] += 1,
                        Tile::Bush => count[3] += 1,
                    }
                }
            }
            let (kind, _) = count.iter().enumerate().max_by_key(|(_, n)| **n).unwrap_or((0, &0));
            px.push(match mark {
                Some(c) => c,
                None if count.iter().sum::<i32>() * 5 >= total * 2 => KINDS[kind],
                None if high * 2 > total => HIGH,
                None => FLOOR,
            });
        }
    }
    (w, h, px)
}

/// Рисует карту по центру области и отмечает то, что важно в режиме: базы и
/// контрольные точки.
pub fn draw(buf: &mut Buffer, area: Rect, map: &MapData, mode: Option<Mode>) {
    let area = area.intersection(buf.area);
    if area.is_empty() || map.w == 0 || map.tiles.len() != map.w as usize * map.h as usize {
        return;
    }
    let k = scale(map, area.width, area.height);
    let (w, h, mut px) = shrink(map, k);
    let show_bases = matches!(mode, Some(Mode::Ctf | Mode::Control));
    let bases = map.bases.filter(|_| show_bases).into_iter().flatten().zip([RED, BLUE]);
    let spots = map.points.iter().filter(|_| mode == Some(Mode::Control)).map(|p| (*p, points::FREE));
    // Точки заданы в половинах клетки.
    for ((x2, y2), col) in bases.map(|((x, y), col)| ((2 * x, 2 * y), col)).chain(spots) {
        // Крестик 3×3: одну точку на большой карте не заметить.
        let at = |v: u16| ((v as f32 + 1.0) / 2.0 / k) as i32;
        for (x, y) in points::cross(at(x2), at(y2)) {
            if (0..w).contains(&x) && (0..h).contains(&y) {
                px[(y * w + x) as usize] = col;
            }
        }
    }
    let rows = (h + 1) / 2;
    let left = area.x + area.width.saturating_sub(w as u16) / 2;
    let top = area.y + area.height.saturating_sub(rows as u16) / 2;
    for row in 0..rows.min(area.height as i32) {
        for col in 0..w.min(area.width as i32) {
            let at = |y: i32| px.get((y * w + col) as usize).copied().unwrap_or([22, 23, 34]);
            buf[(left + col as u16, top + row as u16)]
                .set_symbol("▀")
                .set_fg(color(at(row * 2)))
                .set_bg(color(at(row * 2 + 1)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_map_fits_any_area() {
        for (w, h) in [(16, 12), (120, 12), (16, 90), (120, 90), (57, 43)] {
            let map = MapData {
                name: "т".into(),
                w,
                h,
                tiles: vec![Tile::Steel; w as usize * h as usize],
                bases: Some([(0, 0), (w - 1, h - 1)]),
                points: vec![(0, 0), (w - 1, h - 1), (2 * w - 2, 2 * h - 2)],
                ..Default::default()
            };
            for (cols, lines) in [(1, 1), (7, 3), (30, 10), (56, 16), (200, 60)] {
                let k = scale(&map, cols, lines);
                let (pw, ph, px) = shrink(&map, k);
                assert!(pw <= cols as i32 && ph <= lines as i32 * 2, "{w}×{h} в {cols}×{lines}");
                assert!(rows(&map, cols, lines) <= lines);
                assert_eq!(px.len(), (pw * ph) as usize);
                let area = Rect::new(0, 0, cols, lines);
                draw(&mut Buffer::empty(area), area, &map, Some(Mode::Control));
            }
        }
    }
}
