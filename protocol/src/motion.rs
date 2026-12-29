//! Движение танка. Одни и те же правила у сервера (он решает) и у клиента
//! (он предсказывает свой танк, чтобы не ждать ответа по сети).

use crate::{Class, Dir, MapData, Tile, TANK, TILE};

/// Сотых долей пикселя в пикселе: в них измеряется скорость.
pub const SUBPIXEL: i32 = 100;

/// Скорость в сотых долях пикселя за такт.
pub fn speed(class: Class, boosted: bool, carrying: bool) -> i32 {
    let mut v = class.stats().speed;
    if boosted {
        v = v * 3 / 2;
    }
    if carrying {
        v = v * 4 / 5; // флаг тяжёлый
    }
    v
}

/// Помещается ли танк с левым верхним углом в точке (x, y).
pub fn tank_fits(tile: impl Fn(i32, i32) -> Tile, x: i32, y: i32) -> bool {
    let (x0, y0) = (x.div_euclid(TILE), y.div_euclid(TILE));
    let (x1, y1) = ((x + TANK - 1).div_euclid(TILE), (y + TANK - 1).div_euclid(TILE));
    (y0..=y1).all(|ty| (x0..=x1).all(|tx| !tile(tx, ty).blocks_tank()))
}

/// Накладываются ли два танка.
pub fn overlap(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() < TANK && (a.1 - b.1).abs() < TANK
}

/// Новое место после сдвига на один пиксель. Упёршись в угол, танк сам
/// доворачивает в проезд. `others` — остальные живые танки.
pub fn advance(
    (x, y): (i32, i32),
    d: Dir,
    fits: impl Fn(i32, i32) -> bool,
    mut others: impl Iterator<Item = (i32, i32)>,
) -> (i32, i32) {
    let (dx, dy) = d.delta();
    let next = if fits(x + dx, y + dy) {
        (x + dx, y + dy)
    } else {
        let snap = |v: i32| (v + TILE / 2).div_euclid(TILE) * TILE;
        let (ax, ay) = if dx == 0 { (snap(x), y) } else { (x, snap(y)) };
        if (ax, ay) == (x, y) || !fits(ax + dx, ay + dy) {
            return (x, y);
        }
        (x + (ax - x).signum(), y + (ay - y).signum())
    };
    // Уже наехавшим друг на друга танкам разъезжаться не мешаем.
    if fits(next.0, next.1) && !others.any(|o| overlap(o, next) && !overlap(o, (x, y))) {
        next
    } else {
        (x, y)
    }
}

impl MapData {
    /// Клетка карты; за границей — сталь.
    pub fn tile(&self, tx: i32, ty: i32) -> Tile {
        let inside = (0..self.w as i32).contains(&tx) && (0..self.h as i32).contains(&ty);
        let i = inside.then(|| (ty * self.w as i32 + tx) as usize);
        i.and_then(|i| self.tiles.get(i)).copied().unwrap_or(Tile::Steel)
    }
}
