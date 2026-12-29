//! Движение танка. Одни и те же правила у сервера (он решает) и у клиента
//! (он предсказывает свой танк, чтобы не ждать ответа по сети).

use crate::{Class, Dir, MapData, Tile, TANK, TILE};

/// Сотых долей пикселя в пикселе: в них измеряется скорость.
pub const SUBPIXEL: i32 = 100;

/// То, по чему едут танки: клетки и высоты.
pub trait Ground {
    fn tile(&self, tx: i32, ty: i32) -> Tile;
    fn high(&self, tx: i32, ty: i32) -> bool;

    /// Нет ли между соседними клетками обрыва.
    fn level(&self, a: (i32, i32), b: (i32, i32)) -> bool {
        let ramp = |(x, y)| self.tile(x, y) == Tile::Ramp;
        self.high(a.0, a.1) == self.high(b.0, b.1) || ramp(a) || ramp(b)
    }

    /// Помещается ли танк с левым верхним углом в точке (x, y): ни препятствий,
    /// ни обрыва под ним. Пандус подходит к обеим высотам.
    fn tank_fits(&self, x: i32, y: i32) -> bool {
        let (x0, y0) = (x.div_euclid(TILE), y.div_euclid(TILE));
        let (x1, y1) = ((x + TANK - 1).div_euclid(TILE), (y + TANK - 1).div_euclid(TILE));
        let mut stands = None;
        for (tx, ty) in (y0..=y1).flat_map(|ty| (x0..=x1).map(move |tx| (tx, ty))) {
            let tile = self.tile(tx, ty);
            if tile.blocks_tank() {
                return false;
            }
            let high = self.high(tx, ty);
            if tile != Tile::Ramp && *stands.get_or_insert(high) != high {
                return false;
            }
        }
        true
    }

    /// Клетка под серединой танка: по ней считается скорость.
    fn under(&self, (x, y): (i32, i32)) -> Tile {
        self.tile((x + TANK / 2).div_euclid(TILE), (y + TANK / 2).div_euclid(TILE))
    }
}

/// Скорость в сотых долях пикселя за такт.
pub fn speed(class: Class, boosted: bool, carrying: bool, under: Tile) -> i32 {
    let mut v = class.stats().speed;
    if boosted {
        v = v * 3 / 2;
    }
    if carrying {
        v = v * 4 / 5; // флаг тяжёлый
    }
    match under {
        Tile::Road => v * 5 / 4,
        Tile::Mud => v * 3 / 5,
        _ => v,
    }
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

impl Ground for MapData {
    /// Клетка карты; за границей — сталь.
    fn tile(&self, tx: i32, ty: i32) -> Tile {
        let inside = (0..self.w as i32).contains(&tx) && (0..self.h as i32).contains(&ty);
        let i = inside.then(|| (ty * self.w as i32 + tx) as usize);
        i.and_then(|i| self.tiles.get(i)).copied().unwrap_or(Tile::Steel)
    }

    fn high(&self, tx: i32, ty: i32) -> bool {
        let inside = (0..self.w as i32).contains(&tx) && (0..self.h as i32).contains(&ty);
        inside && self.high.get((ty * self.w as i32 + tx) as usize).copied().unwrap_or(false)
    }
}

/// Полёт снаряда над обрывами. Сверху вниз он летит свободно, а снизу достаёт
/// только до крайней клетки высоты: дальше танки снизу не видны.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    high: bool,
    /// Последняя клетка, над которой пролетел.
    cell: (i32, i32),
    /// Крайняя клетка высоты, задетая снизу.
    edge: Option<(i32, i32)>,
}

impl Flight {
    pub fn new(g: &impl Ground, cell: (i32, i32)) -> Self {
        // С пандуса стреляют и вверх, и вниз.
        let high = g.high(cell.0, cell.1) || g.tile(cell.0, cell.1) == Tile::Ramp;
        Self { high, cell, edge: None }
    }

    /// Снаряд влетает в клетку; `false` — врезался в склон.
    pub fn enter(&mut self, g: &impl Ground, cell: (i32, i32)) -> bool {
        if cell == self.cell {
            return true;
        }
        self.cell = cell;
        if g.tile(cell.0, cell.1) == Tile::Ramp {
            return true;
        }
        match (self.high, g.high(cell.0, cell.1)) {
            (true, high) => self.high = high,
            (false, false) => self.edge = None,
            (false, true) => return self.edge.replace(cell).is_none(),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Низина слева, высота с шестой клетки, пандус в строке 3.
    fn cliff() -> MapData {
        let mut tiles = vec![Tile::Floor; 200];
        tiles[3 * 20 + 5] = Tile::Ramp;
        let high = (0..200).map(|i| i % 20 >= 6).collect();
        MapData { name: "x".into(), w: 20, h: 10, tiles, high, ..Default::default() }
    }

    fn drive(m: &MapData, mut p: (i32, i32), d: Dir, n: usize) -> (i32, i32) {
        for _ in 0..n {
            p = advance(p, d, |x, y| m.tank_fits(x, y), std::iter::empty());
        }
        p
    }

    #[test]
    fn heights_are_reached_only_by_the_ramp() {
        let m = cliff();
        assert_eq!(drive(&m, (10, 30), Dir::Right, 60), (25, 30), "упёрся в склон");
        assert_eq!(drive(&m, (10, 15), Dir::Right, 60), (70, 15), "въехал по пандусу");
        assert_eq!(drive(&m, (70, 15), Dir::Left, 60), (10, 15), "и съехал");
        assert_eq!(drive(&m, (70, 30), Dir::Left, 60), (30, 30), "с обрыва не падает");
    }

    #[test]
    fn bullets_fly_down_but_not_up() {
        let m = cliff();
        let reach = |from: i32, to: i32, y: i32| {
            let mut f = Flight::new(&m, (from, y));
            let step = (to - from).signum();
            let mut x = from;
            while x != to && f.enter(&m, (x + step, y)) {
                x += step;
            }
            x
        };
        assert_eq!(reach(12, 0, 7), 0, "сверху вниз");
        assert_eq!(reach(0, 12, 7), 6, "снизу — только до края");
        assert_eq!(reach(5, 12, 3), 12, "с пандуса — вверх");
        assert_eq!(reach(5, 0, 3), 0, "и вниз");
    }

    #[test]
    fn ground_changes_speed() {
        let v = |t| speed(Class::Medium, false, false, t);
        assert!(v(Tile::Road) > v(Tile::Floor) && v(Tile::Floor) > v(Tile::Mud));
        assert_eq!(v(Tile::Floor), Class::Medium.stats().speed);
    }
}
