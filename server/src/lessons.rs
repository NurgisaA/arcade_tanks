//! Уроки с бафами: короткие задачи, где польза ящика видна сразу.
//!
//! В гонках (`Fork`, `Race`) надо быстрее доехать до отметки, а ускорение лежит
//! в стороне: иногда крюк окупается, иногда нет. В `Heal` подбитому танку
//! предстоит дуэль, и рядом ремонт.

use super::*;

type Cell = (i32, i32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lesson {
    /// Развилка: стальной остров или вода между двумя дорогами.
    Fork,
    /// То же на обычной случайной карте.
    Race,
    Heal,
}

impl Lesson {
    pub const ALL: [Lesson; 3] = [Lesson::Fork, Lesson::Race, Lesson::Heal];
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Task {
    /// Куда доехать.
    pub goal: Option<Cell>,
    /// Где лежит ящик: другие в уроке не появляются.
    spot: (i32, i32),
    /// Брать ли ящик, см. `ANSWERS`.
    pub answer: u8,
}

/// Ответы: крюк не окупится, окупится, почти всё равно, ящик и так по дороге,
/// баф здесь бесполезен.
const FAR: u8 = 0;
const TAKE: u8 = 1;
const EVEN: u8 = 2;
const ON_WAY: u8 = 3;
const USELESS: u8 = 4;

fn middle((x, y): Cell) -> (i32, i32) {
    (x * TILE + TILE / 2, y * TILE + TILE / 2)
}

fn cell((x, y): (i32, i32)) -> Cell {
    (x.div_euclid(TILE), y.div_euclid(TILE))
}

/// Развилка: карта, старт, финиш и место ящика на одной из дорог.
fn fork(rng: &mut StdRng) -> (Map, Cell, Cell, Cell) {
    let (w, h) = (rng.gen_range(24..=44), rng.gen_range(7..=22));
    let (flip, turn) = (rng.gen::<bool>(), rng.gen::<bool>());
    let at = |(x, y): Cell| {
        let x = if flip { w - 1 - x } else { x };
        if turn {
            (y, x)
        } else {
            (x, y)
        }
    };
    let mut map = if turn { Map::empty(h, w) } else { Map::empty(w, h) };
    let wall = if rng.gen() { Tile::Steel } else { Tile::Water };
    for (x, y) in (3..w - 3).flat_map(|x| (2..h - 2).map(move |y| (x, y))) {
        let (x, y) = at((x, y));
        map.set(x, y, wall);
    }
    map.reach = map.tiles.iter().map(|t| *t == Tile::Floor).collect();
    let road = if rng.gen() { rng.gen_range(0..2) } else { h - 1 - rng.gen_range(0..2) };
    let start = at((1, rng.gen_range(0..h)));
    let goal = at((w - 2, rng.gen_range(0..h)));
    (map, start, goal, at((rng.gen_range(3..=8), road)))
}

impl Game {
    /// Случайная свободная клетка.
    fn floor(&self, rng: &mut StdRng) -> Cell {
        loop {
            let c = (rng.gen_range(0..self.map.w), rng.gen_range(0..self.map.h));
            if self.map.reachable(c.0, c.1) && self.map.tile(c.0, c.1) == Tile::Floor {
                return c;
            }
        }
    }

    fn put(&mut self, i: usize, c: Cell, rng: &mut StdRng) {
        let t = &mut self.tanks[i];
        (t.x, t.y, t.acc, t.up) = (c.0 * TILE, c.1 * TILE, 0, false);
        t.dir = Dir::ALL[rng.gen_range(0..4)];
    }

    /// Превращает начатый матч в урок для танка `id`.
    pub(super) fn lesson(&mut self, lesson: Lesson, id: u32, rng: &mut StdRng) -> Task {
        self.flags.clear();
        self.points.clear();
        let i = self.index_of(id).unwrap();
        loop {
            let task = match lesson {
                Lesson::Heal => self.heal(i, rng),
                _ => self.race(i, lesson == Lesson::Fork, rng),
            };
            if let Some(task) = task {
                return task;
            }
        }
    }

    fn race(&mut self, i: usize, forked: bool, rng: &mut StdRng) -> Option<Task> {
        let (start, goal, spot);
        if forked {
            (self.map, start, goal, spot) = fork(rng);
        } else {
            self.map = Map::generate(48, 32, rng);
            (start, goal, spot) = (self.floor(rng), self.floor(rng), self.floor(rng));
        }
        self.map.points.clear();
        self.put(i, start, rng);
        let at = middle(spot);
        // О ящике вне обзора танк не знает.
        if spot == start || spot == goal || !Self::in_reach(&self.eye(&self.tanks[i]), at.0, at.1) {
            return None;
        }
        let direct = self.map.trip(start, goal).filter(|d| (12..=70).contains(d))?;
        let (to, rest) = (self.map.trip(start, spot)?, self.map.trip(spot, goal)?);
        let extra = to + rest - direct;
        // Ускорение — в полтора раза, пока не кончится.
        let speed = motion::speed(self.tanks[i].class, false, false, Tile::Floor);
        let most = EFFECT as i32 * speed / motion::SUBPIXEL / TILE / 2;
        let gain = (rest / 3).min(most) - extra;
        let useless = rng.gen_bool(0.15);
        let kind = if useless {
            use PickupKind::*;
            *[Ghost, Radar, Rapid, Power, Pierce].choose(rng).unwrap()
        } else {
            PickupKind::Speed
        };
        let answer = match (useless, extra, gain) {
            (true, 4.., _) => USELESS,
            (true, ..) => EVEN,
            (_, ..=2, _) => ON_WAY,
            (_, _, 4..) => TAKE,
            (_, _, ..=-4) => FAR,
            _ => EVEN,
        };
        // Простых и спорных задач много, а учат настоящие развилки.
        let skip = match answer {
            TAKE => 0.0,
            FAR => {
                if forked {
                    0.0
                } else {
                    0.7
                }
            }
            USELESS => 0.3,
            _ => 0.85,
        };
        if rng.gen_bool(skip) {
            return None;
        }
        self.pickups = vec![Pickup { x: at.0, y: at.1, kind }];
        Some(Task { goal: Some(goal), spot: at, answer })
    }

    fn heal(&mut self, i: usize, rng: &mut StdRng) -> Option<Task> {
        let foe = (0..self.tanks.len()).find(|k| *k != i)?;
        let (start, spot, other) = (self.floor(rng), self.floor(rng), self.floor(rng));
        let near =
            |to, range: std::ops::RangeInclusive<i32>| self.map.trip(start, to).filter(|d| range.contains(d));
        near(spot, 3..=8)?;
        near(other, 9..=18)?;
        self.put(i, start, rng);
        self.put(foe, other, rng);
        let at = middle(spot);
        if !Self::in_reach(&self.eye(&self.tanks[i]), at.0, at.1) {
            return None;
        }
        // Иногда танк цел, и ремонт ему не нужен.
        let hurt = rng.gen_bool(0.8);
        if hurt {
            self.tanks[i].hp = UNIT;
        }
        self.pickups = vec![Pickup { x: at.0, y: at.1, kind: PickupKind::Repair }];
        Some(Task { goal: None, spot: at, answer: if hurt { TAKE } else { EVEN } })
    }

    /// Победители, если урок закончен.
    pub(super) fn lesson_end(&mut self, task: &Task, id: u32) -> Option<Vec<u32>> {
        self.pickups.retain(|p| (p.x, p.y) == task.spot);
        if let Some(goal) = task.goal {
            return (cell(self.get(id)?.center()) == goal).then(|| vec![id]);
        }
        let fallen = self.tanks.iter().any(|t| t.deaths > 0);
        fallen.then(|| self.tanks.iter().filter(|t| t.deaths == 0).map(|t| t.id).collect())
    }
}
