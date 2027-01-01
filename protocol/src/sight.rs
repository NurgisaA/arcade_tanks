//! Обзор и полёт снарядов на двух уровнях. Одни правила у сервера (он решает,
//! кого прислать) и у клиента (он рисует туман).
//!
//! Между уровнями и видно, и можно стрелять, только если тот, кто наверху,
//! стоит у края. Пандус — открытый склон: через него видно в обе стороны.

use crate::motion::Ground;
use crate::{Dir, FlagView, PointView, Team, Tile, POINT_RADIUS, TILE};

type Cell = (i32, i32);

/// Насколько далеко от середины танка может быть обрыв, чтобы считаться краем.
const EDGE: i32 = 7;
/// Круг, видимый вокруг любого танка, в пикселях. Дальний обзор — только вперёд.
const AROUND: i32 = 24;

/// Насколько видно вокруг своего флага, пока он на базе, в пикселях.
const FLAG_SIGHT: i32 = 25;

/// Круг, где команда видит всё, даже если рядом никого нет: стены не мешают.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Post {
    pub at: (i32, i32),
    pub radius: i32,
}

impl Post {
    pub fn covers(&self, (x, y): (i32, i32)) -> bool {
        (x - self.at.0).pow(2) + (y - self.at.1).pow(2) <= self.radius.pow(2)
    }

    /// Посты команды: свой флаг на базе и занятые точки.
    pub fn of<'a>(
        team: Team,
        flags: &'a [FlagView],
        points: &'a [PointView],
    ) -> impl Iterator<Item = Post> + 'a {
        let flags = flags.iter().filter(move |f| f.home && f.team == team);
        let points = points.iter().filter(move |p| p.owner == team);
        flags
            .map(|f| Post { at: (f.x as i32, f.y as i32), radius: FLAG_SIGHT })
            .chain(points.map(|p| Post { at: (p.x2 as i32 / 2, p.y2 as i32 / 2), radius: POINT_RADIUS }))
    }
}

fn cell_of((x, y): (i32, i32)) -> Cell {
    (x.div_euclid(TILE), y.div_euclid(TILE))
}

/// Середина клетки в пикселях.
pub fn middle((tx, ty): Cell) -> (i32, i32) {
    (tx * TILE + TILE / 2, ty * TILE + TILE / 2)
}

/// Видно ли из точки `a` точку `b`; `up` — верхний ли уровень.
pub fn sight(g: &impl Ground, a: ((i32, i32), bool), b: ((i32, i32), bool)) -> bool {
    // Считаем от верхнего: край ищем у него.
    let ((from, from_up), (to, to_up)) = if b.1 && !a.1 { (b, a) } else { (a, b) };
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let n = dx.abs().max(dy.abs());
    let (mut prev, goal) = (cell_of(from), cell_of(to));
    let mut low = !from_up;
    for k in 1..=n {
        let round = |d: i32| (2 * d * k + n * d.signum()) / (2 * n);
        let cell = cell_of((from.0 + round(dx), from.1 + round(dy)));
        if cell == prev {
            continue;
        }
        let tile = g.tile(cell.0, cell.1);
        if cell != goal && tile.blocks_sight() {
            return false;
        }
        if low {
            if !g.joined(prev, cell, false) {
                return false;
            }
        } else if !to_up && !g.supports(cell, true) {
            let slope = g.tile(prev.0, prev.1) == Tile::Ramp;
            if !slope && k > EDGE {
                return false;
            }
            low = true;
        }
        prev = cell;
    }
    from_up == to_up || low || g.tile(goal.0, goal.1) == Tile::Ramp
}

/// Взгляд танка: круг рядом с ним и клин вперёд.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Eye {
    pub at: (i32, i32),
    pub up: bool,
    pub dir: Dir,
    /// Дальность вперёд в пикселях.
    pub range: i32,
}

impl Eye {
    /// Дальность обзора: с пандуса видно на четверть дальше.
    pub fn range(g: &impl Ground, at: (i32, i32), view: i32) -> i32 {
        let (tx, ty) = cell_of(at);
        if g.tile(tx, ty) == Tile::Ramp {
            view * 5 / 4
        } else {
            view
        }
    }

    /// Попадает ли место в круг или клин; стены не учитываются.
    pub fn covers(&self, (x, y): (i32, i32)) -> bool {
        let (dx, dy) = (x - self.at.0, y - self.at.1);
        let (d2, near) = (dx * dx + dy * dy, self.range.min(AROUND));
        if d2 <= near * near {
            return true;
        }
        let (fx, fy) = self.dir.delta();
        let (along, aside) = (dx * fx + dy * fy, (dx * fy).abs() + (dy * fx).abs());
        d2 <= self.range * self.range && along > 0 && aside * 5 <= along * 6
    }

    fn levels(&self, g: &impl Ground) -> impl Iterator<Item = bool> {
        let (tx, ty) = cell_of(self.at);
        let ramp = g.tile(tx, ty) == Tile::Ramp;
        let up = self.up;
        [true, false].into_iter().filter(move |l| ramp || *l == up)
    }

    /// Видно ли место на этом уровне.
    pub fn sees(&self, g: &impl Ground, at: (i32, i32), up: bool) -> bool {
        self.covers(at) && self.levels(g).any(|l| sight(g, (self.at, l), (at, up)))
    }

    /// Видно ли место хотя бы на одном уровне, который там есть.
    pub fn sees_any(&self, g: &impl Ground, at: (i32, i32)) -> bool {
        self.covers(at)
            && [true, false].into_iter().any(|up| {
                g.supports(cell_of(at), up) && self.levels(g).any(|l| sight(g, (self.at, l), (at, up)))
            })
    }

    /// Виден ли танк с серединой `at`: достаточно любого его угла. Проверка
    /// взаимна — кто видит за угол, того видно и оттуда.
    pub fn sees_tank(&self, g: &impl Ground, at: (i32, i32), up: bool) -> bool {
        if !self.covers(at) {
            return false;
        }
        let (tx, ty) = cell_of(at);
        let both = g.tile(tx, ty) == Tile::Ramp;
        let spots = [(0, 0), (-2, -2), (2, -2), (-2, 2), (2, 2)];
        let shift = |p: (i32, i32), d: (i32, i32)| (p.0 + d.0, p.1 + d.1);
        self.levels(g).any(|mine| {
            [true, false].into_iter().filter(|l| both || *l == up).any(|its| {
                spots.iter().any(|d| {
                    sight(g, (self.at, mine), (shift(at, *d), its))
                        || sight(g, (shift(self.at, *d), mine), (at, its))
                })
            })
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Level {
    Low,
    Up,
    /// Выпущен с края вниз: заденет и низину, и другую высоту.
    Both,
}

/// Полёт снаряда над клетками.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    from: (i32, i32),
    cell: Cell,
    level: Level,
    /// Летит снизу над крайней клеткой высоты или моста: заденет и верхних.
    edge: bool,
    /// Врезался в крайнюю клетку склона: дальше неё не пролетит.
    inside: bool,
}

impl Flight {
    /// `from` — середина танка.
    pub fn new(from: (i32, i32), up: bool) -> Self {
        let level = if up { Level::Up } else { Level::Low };
        Self { from, cell: cell_of(from), level, edge: false, inside: false }
    }

    /// Снаряд сдвинулся; `false` — врезался в склон.
    pub fn enter(&mut self, g: &impl Ground, at: (i32, i32)) -> bool {
        let cell = cell_of(at);
        if cell == self.cell {
            return true;
        }
        let tile = |c: Cell| g.tile(c.0, c.1);
        let (prev, next) = (tile(self.cell), tile(cell));
        self.cell = cell;
        self.edge = false;
        let low = self.level == Level::Low;
        if next == Tile::Ramp {
            // Из-под моста на пандус хода нет.
            return !(low && (prev.is_span() || self.inside));
        }
        if next.is_span() {
            if prev == Tile::Ramp {
                self.level = Level::Up;
            } else if low {
                self.edge = !prev.is_span();
            }
            return !self.inside;
        }
        if g.high(cell.0, cell.1) {
            if !low || prev == Tile::Ramp {
                self.level = Level::Up;
                return true;
            }
            if self.inside || prev.is_span() {
                return false;
            }
            (self.inside, self.edge) = (true, true);
            return true;
        }
        self.inside = false;
        let flown = (at.0 - self.from.0).abs().max((at.1 - self.from.1).abs());
        if self.level == Level::Up && (prev == Tile::Ramp || flown <= EDGE) {
            self.level = Level::Both;
        }
        true
    }

    /// Заденет ли танк, который сейчас на его пути.
    pub fn hits(&self, g: &impl Ground, up: bool) -> bool {
        match self.level {
            _ if g.tile(self.cell.0, self.cell.1) == Tile::Ramp => true,
            Level::Both => true,
            Level::Up => up,
            Level::Low => !up || self.edge,
        }
    }

    /// Летит ли по верхнему уровню.
    pub fn up(&self) -> bool {
        self.level != Level::Low
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapData;

    /// Высота: столбцы 6–11. В строке 3 — пандус (5) и туннель под высотой в
    /// строке 7, в строке 5 справа — мост (12–15) к второй высоте (16–19).
    fn map() -> MapData {
        let mut tiles = vec![Tile::Floor; 24 * 12];
        tiles[3 * 24 + 5] = Tile::Ramp;
        (6..12).for_each(|x| tiles[7 * 24 + x] = Tile::Tunnel);
        (12..16).for_each(|x| tiles[5 * 24 + x] = Tile::Bridge);
        let high = (0..24 * 12).map(|i| matches!(i % 24, 6..=11 | 16..=19)).collect();
        MapData { name: "x".into(), w: 24, h: 12, tiles, high, ..Default::default() }
    }

    /// (виден, достаёт ли снаряд) — в обе стороны одинаково.
    fn contact(a: (Cell, bool), b: (Cell, bool)) -> (bool, bool) {
        let g = map();
        let seen = |a: (Cell, bool), b: (Cell, bool)| sight(&g, (middle(a.0), a.1), (middle(b.0), b.1));
        assert_eq!(seen(a, b), seen(b, a), "{a:?} {b:?}");
        let shot = |a: (Cell, bool), b: (Cell, bool)| {
            let (from, to) = (middle(a.0), middle(b.0));
            let (dx, dy) = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
            let (mut p, mut f) = (from, Flight::new(from, a.1));
            while p != to {
                p = (p.0 + dx, p.1 + dy);
                if !f.enter(&g, p) {
                    return false;
                }
            }
            f.hits(&g, b.1)
        };
        assert_eq!(shot(a, b), shot(b, a), "{a:?} {b:?}");
        (seen(a, b), shot(a, b))
    }

    #[test]
    fn levels_meet_only_at_the_edge() {
        assert_eq!(contact(((6, 9), true), ((1, 9), false)), (true, true), "верхний у края");
        assert_eq!(contact(((8, 9), true), ((1, 9), false)), (false, false), "верхний отъехал");
        assert_eq!(contact(((8, 9), true), ((5, 9), false)), (false, false), "и вплотную не видно");
        assert_eq!(contact(((8, 3), true), ((1, 3), false)), (true, true), "через пандус видно");
        assert_eq!(contact(((8, 9), true), ((18, 9), true)), (true, true), "с высоты на высоту");
        assert_eq!(contact(((4, 9), false), ((13, 9), false)), (false, false), "высота заслоняет");
    }

    #[test]
    fn bridges_and_tunnels_separate_levels() {
        assert!(!contact(((13, 5), true), ((13, 5), false)).0, "на мосту и под ним");
        assert_eq!(contact(((13, 2), false), ((13, 9), false)), (true, true), "под мостом насквозь");
        assert_eq!(contact(((13, 5), true), ((13, 9), false)), (true, true), "с моста вниз");
        assert_eq!(contact(((9, 5), true), ((18, 5), true)), (true, true), "вдоль моста");
        assert_eq!(contact(((3, 7), false), ((14, 7), false)), (true, true), "через туннель");
        assert_eq!(contact(((8, 7), false), ((8, 9), true)), (false, false), "из туннеля наверх");
        assert!(!contact(((8, 7), false), ((8, 7), true)).0);
    }

    #[test]
    fn view_is_a_wedge_with_a_circle() {
        let g = MapData { w: 60, h: 60, tiles: vec![Tile::Floor; 3600], ..map() };
        let g = MapData { high: vec![], ..g };
        let eye = Eye { at: (150, 150), up: false, dir: Dir::Right, range: 70 };
        assert!(eye.sees(&g, (215, 150), false) && eye.sees(&g, (195, 180), false));
        assert!(!eye.sees(&g, (110, 150), false), "далеко сзади");
        assert!(eye.sees(&g, (130, 150), false), "рядом сзади");
        let mut walled = g.clone();
        walled.tiles[30 * 60 + 34] = Tile::Brick;
        assert!(!eye.sees(&walled, (195, 150), false), "за стеной");
        assert!(eye.sees_any(&walled, (172, 152)), "саму стену видно");
    }
}
