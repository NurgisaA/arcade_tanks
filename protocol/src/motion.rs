//! Движение танка. Одни и те же правила у сервера (он решает) и у клиента
//! (он предсказывает свой танк, чтобы не ждать ответа по сети).

use crate::{Class, Dir, MapData, Pivot, Tile, TANK, TILE};

/// Сотых долей пикселя в пикселе: в них измеряется скорость.
pub const SUBPIXEL: i32 = 100;

/// На чём стоит танк: какие уровни ему здесь доступны.
struct Footing {
    low: bool,
    up: bool,
    ramp: bool,
}

/// То, по чему едут танки: клетки и высоты.
///
/// Уровней два. На обычной клетке он один, у моста и туннеля — оба сразу, а
/// пандус переводит с одного на другой.
pub trait Ground {
    fn tile(&self, tx: i32, ty: i32) -> Tile;
    fn high(&self, tx: i32, ty: i32) -> bool;

    /// Есть ли у клетки этот уровень.
    fn supports(&self, (x, y): (i32, i32), up: bool) -> bool {
        let t = self.tile(x, y);
        t == Tile::Ramp || t.is_span() || self.high(x, y) == up
    }

    /// Можно ли проехать между соседними клетками по этому уровню. Под мост и
    /// в туннель с пандуса не попасть: он ведёт наверх.
    fn joined(&self, a: (i32, i32), b: (i32, i32), up: bool) -> bool {
        let (ta, tb) = (self.tile(a.0, a.1), self.tile(b.0, b.1));
        let sealed = !up && (ta == Tile::Ramp && tb.is_span() || tb == Tile::Ramp && ta.is_span());
        self.supports(a, up) && self.supports(b, up) && !sealed
    }

    /// Обрыв между поверхностями соседних клеток: у моста и туннеля это верх.
    fn cliff(&self, a: (i32, i32), b: (i32, i32)) -> bool {
        let top = |(x, y)| self.high(x, y) || self.tile(x, y).is_span();
        let ramp = |(x, y)| self.tile(x, y) == Tile::Ramp;
        top(a) != top(b) && !ramp(a) && !ramp(b)
    }

    /// `None` — танк с углом в (x, y) упёрся бы в препятствие.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn footing(&self, x: i32, y: i32) -> Option<Footing> {
        let (x0, y0) = (x.div_euclid(TILE), y.div_euclid(TILE));
        let (x1, y1) = ((x + TANK - 1).div_euclid(TILE), (y + TANK - 1).div_euclid(TILE));
        let mut f = Footing { low: true, up: true, ramp: false };
        let mut span = false;
        for c in (y0..=y1).flat_map(|ty| (x0..=x1).map(move |tx| (tx, ty))) {
            let tile = self.tile(c.0, c.1);
            if tile.blocks_tank() {
                return None;
            }
            f.low &= self.supports(c, false);
            f.up &= self.supports(c, true);
            f.ramp |= tile == Tile::Ramp;
            span |= tile.is_span();
        }
        f.low &= !(f.ramp && span);
        Some(f)
    }

    /// Помещается ли танк хоть на каком-нибудь уровне.
    fn tank_fits(&self, x: i32, y: i32) -> bool {
        self.footing(x, y).is_some_and(|f| f.low || f.up)
    }

    /// Уровень танка после переезда из `from` в `to`; `None` — не проехать.
    /// Сменить уровень можно только с пандуса.
    fn climb(&self, from: (i32, i32), up: bool, to: (i32, i32)) -> Option<bool> {
        let f = self.footing(to.0, to.1)?;
        let at = |up| if up { f.up } else { f.low };
        if at(up) {
            return Some(up);
        }
        (at(!up) && self.on_ramp(from)).then_some(!up)
    }

    /// Касается ли танк пандуса.
    fn on_ramp(&self, (x, y): (i32, i32)) -> bool {
        self.footing(x, y).is_some_and(|f| f.ramp)
    }

    /// Мешают ли друг другу танки: один под мостом, другой на нём — нет.
    fn same_floor(&self, a: ((i32, i32), bool), b: ((i32, i32), bool)) -> bool {
        a.1 == b.1 || self.on_ramp(a.0) || self.on_ramp(b.0)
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

/// Тактов на поворот на четверть круга; разворот вдвое дольше.
pub const QUARTER: u8 = 4;
/// Тактов на полный круг, они же — деления угла.
pub const ROUND: u8 = 4 * QUARTER;
const CLOCKWISE: [Dir; 4] = [Dir::Up, Dir::Right, Dir::Down, Dir::Left];

fn angle(d: Dir) -> u8 {
    CLOCKWISE.iter().position(|c| *c == d).unwrap_or(0) as u8 * QUARTER
}

/// Сколько тактов осталось крутиться.
pub fn left((goal, now): (Dir, u8)) -> u8 {
    let right = (angle(goal) + ROUND - now % ROUND) % ROUND;
    right.min(ROUND - right)
}

/// Куда танк едет в этот такт, если игрок хочет в сторону `want`. `slow` —
/// поворот занимает время, и, пока он идёт, танк стоит. Передумал — крутится
/// обратно с того же угла; отпустил кнопку — доворачивает до конца.
pub fn steer(dir: &mut Dir, pivot: &mut Pivot, want: Option<Dir>, slow: bool) -> Option<Dir> {
    if !slow {
        (*dir, *pivot) = (want.unwrap_or(*dir), None);
        return want;
    }
    let goal = want.or(pivot.map(|p| p.0))?;
    let now = pivot.map_or(angle(*dir), |p| p.1 % ROUND);
    if now == angle(goal) {
        (*dir, *pivot) = (goal, None);
        return want;
    }
    let right = (angle(goal) + ROUND - now) % ROUND <= ROUND / 2;
    let now = (now + if right { 1 } else { ROUND - 1 }) % ROUND;
    if now.is_multiple_of(QUARTER) {
        // Прошёл через ровный угол: смотрит и стреляет уже туда.
        *dir = CLOCKWISE[(now / QUARTER) as usize];
    }
    *pivot = (now != angle(goal)).then_some((goal, now));
    None
}

/// Накладываются ли два танка.
pub fn overlap(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() < TANK && (a.1 - b.1).abs() < TANK
}

/// Новое место и уровень после сдвига на один пиксель. Упёршись в угол, танк
/// сам доворачивает в проезд. `others` — остальные живые танки.
pub fn advance(
    ground: &impl Ground,
    ((x, y), up): ((i32, i32), bool),
    d: Dir,
    mut others: impl Iterator<Item = ((i32, i32), bool)>,
) -> ((i32, i32), bool) {
    let stay = ((x, y), up);
    let (dx, dy) = d.delta();
    let climb = |to| ground.climb((x, y), up, to);
    let next = if climb((x + dx, y + dy)).is_some() {
        (x + dx, y + dy)
    } else {
        let snap = |v: i32| (v + TILE / 2).div_euclid(TILE) * TILE;
        let (ax, ay) = if dx == 0 { (snap(x), y) } else { (x, snap(y)) };
        if (ax, ay) == (x, y) || climb((ax + dx, ay + dy)).is_none() {
            return stay;
        }
        (x + (ax - x).signum(), y + (ay - y).signum())
    };
    let Some(level) = climb(next) else { return stay };
    // Уже наехавшим друг на друга танкам разъезжаться не мешаем.
    let blocked =
        others.any(|o| overlap(o.0, next) && !overlap(o.0, (x, y)) && ground.same_floor(o, (next, level)));
    if blocked {
        stay
    } else {
        (next, level)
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

    fn drive(m: &MapData, p: (i32, i32), up: bool, d: Dir) -> ((i32, i32), bool) {
        (0..60).fold((p, up), |at, _| advance(m, at, d, std::iter::empty()))
    }

    #[test]
    fn heights_are_reached_only_by_the_ramp() {
        let m = cliff();
        assert_eq!(drive(&m, (10, 30), false, Dir::Right), ((25, 30), false), "упёрся в склон");
        assert_eq!(drive(&m, (10, 15), false, Dir::Right), ((70, 15), true), "въехал по пандусу");
        assert_eq!(drive(&m, (70, 15), true, Dir::Left), ((10, 15), false), "и съехал");
        assert_eq!(drive(&m, (70, 30), true, Dir::Left), ((30, 30), true), "с обрыва не падает");
    }

    #[test]
    fn bridges_have_two_floors() {
        // Мост: пандус, четыре клетки, пандус; вокруг низина.
        let mut m = cliff();
        m.high.clear();
        for x in 5..11 {
            m.tiles[3 * 20 + x] = if x == 5 || x == 10 { Tile::Ramp } else { Tile::Bridge };
        }
        assert_eq!(drive(&m, (5, 15), false, Dir::Right), ((65, 15), false), "по мосту и вниз");
        let on = (0..20).fold(((25, 15), false), |at, _| advance(&m, at, Dir::Right, std::iter::empty()));
        assert_eq!(on, ((45, 15), true));
        assert_eq!(advance(&m, on, Dir::Down, std::iter::empty()), on, "с моста не съехать");
        assert_eq!(drive(&m, (35, 0), false, Dir::Down), ((35, 45), false), "под мостом");
        assert_eq!(drive(&m, (35, 15), false, Dir::Left), ((30, 15), false), "под мостом нет пандуса");
        // Верхний нижнему не мешает, а на одном уровне — мешает.
        let go = |up| advance(&m, ((35, 10), false), Dir::Down, [((35, 15), up)].into_iter());
        assert_eq!(go(true), ((35, 11), false));
        assert_eq!(go(false), ((35, 10), false));
    }

    #[test]
    fn ground_changes_speed() {
        let v = |t| speed(Class::Medium, false, false, t);
        assert!(v(Tile::Road) > v(Tile::Floor) && v(Tile::Floor) > v(Tile::Mud));
        assert_eq!(v(Tile::Floor), Class::Medium.stats().speed);
    }
}
