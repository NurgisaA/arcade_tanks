//! Нейробот: что он видит и как принимает решения.
//!
//! Сеть получает только то, что сервер прислал бы игроку на его месте: видимых
//! врагов, предметы в обзоре, карту и общие для всех флаги, точки и зону.
//! Те же наблюдения идут и на обучение (`gym.rs`), и в игру.

use super::*;
use crate::net::Net;

/// Каналы и сторона квадрата клеток вокруг танка.
pub const CHANNELS: usize = 19;
pub const SIDE: usize = 21;
pub const GRID: usize = CHANNELS * SIDE * SIDE;
/// Сколько чисел описывает всё остальное.
pub const FACTS: usize = 390;
/// Решение принимается раз в столько тактов — десять раз в секунду.
pub const EVERY: u32 = 3;
/// Столько тактов помним, где видели врага.
const MEMORY: u32 = 6 * SEC;
/// Маршрут пересчитывается не реже: стены ломаются.
const STALE: u32 = 2 * SEC;

type Cell = (i32, i32);

/// Решение сети.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Act {
    /// 0 — стоять, 1–4 — `Dir::ALL`.
    pub go: u8,
    pub fire: bool,
    pub build: bool,
}

impl Act {
    pub fn dir(self) -> Option<Dir> {
        (self.go > 0).then(|| Dir::ALL[(self.go as usize - 1) % 4])
    }
    #[cfg(feature = "gym")]
    pub fn from_dir(d: Option<Dir>) -> u8 {
        d.map_or(0, |d| d as u8 + 1)
    }
}

struct Seen {
    id: u32,
    at: (i32, i32),
    tick: u32,
}

#[derive(Default, Clone, Copy)]
struct Route {
    from: Option<(Cell, bool, Cell)>,
    until: u32,
    dir: Option<Dir>,
}

/// Память нейробота между решениями.
/// Куда ехать и по какой метке.
pub(super) type Order = (Option<Cell>, Option<TeamCall>);

#[derive(Default)]
pub struct Mind {
    seen: Vec<Seen>,
    wander: Option<Cell>,
    wander_until: u32,
    /// Метка товарища или приказ командира: важнее обычной цели режима.
    pub(super) order: Option<Cell>,
    /// Если это метка — какая.
    pub(super) call: Option<TeamCall>,
    routes: [Route; 5],
    hit: Option<(Dir, u32)>,
    pub act: Act,
    last_pos: (i32, i32),
    /// Думает сам; при обучении решения приходят снаружи.
    auto: bool,
    grid: Vec<u8>,
    facts: Vec<f32>,
}

impl Mind {
    pub(super) fn thinking() -> Self {
        Self { auto: true, grid: vec![0; GRID], facts: vec![0.0; FACTS], ..Self::default() }
    }

    pub(super) fn listen(&mut self, (order, call): Order) {
        (self.order, self.call) = (order, call);
    }
}

/// Пишет числа по порядку; каждый раздел занимает ровно своё место.
struct Facts<'a>(&'a mut [f32], usize);

impl Facts<'_> {
    fn put(&mut self, v: f32) {
        self.0[self.1] = v;
        self.1 += 1;
    }
    fn flag(&mut self, v: bool) {
        self.put(v as u8 as f32);
    }
    fn one(&mut self, n: usize, at: Option<usize>) {
        (0..n).for_each(|k| self.flag(at == Some(k)));
    }
    /// Место раздела: недописанное остаётся нулями.
    fn section(&mut self, len: usize, fill: impl FnOnce(&mut Self)) {
        let start = self.1;
        fill(self);
        assert!(self.1 <= start + len, "раздел больше {len}: {}", self.1 - start);
        self.1 = start + len;
    }
}

fn cell((x, y): (i32, i32)) -> Cell {
    (x.div_euclid(TILE), y.div_euclid(TILE))
}

fn far(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

/// Сколько ещё крутиться: 0 — уже едет, 1 — полный разворот.
fn turning(t: &Tank) -> f32 {
    t.pivot.map_or(0.0, |p| motion::left(p) as f32 / (motion::ROUND / 2) as f32)
}

/// Входов под класс три, а классов четыре: механик — это «ни один из трёх».
/// Так прежние веса остаются годными.
fn known(class: Class) -> Option<usize> {
    Some(class as usize).filter(|k| *k < 3)
}

impl Game {
    /// Решение нейробота на этот такт: новое — раз в `EVERY` тактов.
    pub(super) fn neuro_think(&mut self, i: usize, brain: &mut BotBrain) -> (Option<Dir>, bool) {
        let due = self.tick.wrapping_add(self.tanks[i].id).is_multiple_of(EVERY);
        let order = if due { self.order(i, brain) } else { Default::default() };
        let Some(mind) = &mut brain.mind else { return (None, false) };
        // Соседи думают в разные такты: нагрузка ровнее.
        if mind.auto && due {
            mind.listen(order);
            let (mut grid, mut facts) = (std::mem::take(&mut mind.grid), std::mem::take(&mut mind.facts));
            self.observe(i, mind, None, &mut grid, &mut facts);
            mind.act = Net::get().decide(&grid, &facts, &mut self.rng);
            (mind.grid, mind.facts) = (grid, facts);
            self.tanks[i].kit.asked = mind.act.build;
        }
        // Начатый поворот доводим до конца: решения чаще, чем четверть круга, и,
        // передумывая, танк крутился бы на месте.
        let turning = self.tanks[i].pivot.map(|p| p.0);
        (turning.or(mind.act.dir()), mind.act.fire)
    }

    /// Что сейчас знает танк `i`. `goal` — куда ехать, если дел нет (при
    /// обучении на примерах — цель учителя).
    pub(super) fn observe(
        &mut self,
        i: usize,
        mind: &mut Mind,
        goal: Option<Cell>,
        grid: &mut [u8],
        facts: &mut [f32],
    ) {
        grid.fill(0);
        facts.fill(0.0);
        let tick = self.tick;
        if let Some(d) = self.tanks[i].struck.take() {
            mind.hit = Some((d, tick));
        }
        let center = self.tanks[i].center();
        let here = cell(center);
        mind.wander = goal.or(mind.wander.filter(|g| *g != here && tick < mind.wander_until));
        if mind.wander.is_none() {
            for _ in 0..20 {
                let p = (self.rng.gen_range(0..self.map.w), self.rng.gen_range(0..self.map.h));
                if self.map.reachable(p.0, p.1) && far(p, here) > 6 {
                    (mind.wander, mind.wander_until) = (Some(p), tick + 25 * SEC);
                    break;
                }
            }
        }

        let me = &self.tanks[i];
        let eye = self.eye(me);
        let stats = me.class.stats();
        let foe = |t: &&Tank| t.alive && t.enemy_of(me.id, me.team);
        let mut foes: Vec<&Tank> = self.tanks.iter().filter(foe).filter(|t| self.sees(me, t)).collect();
        foes.sort_by_key(|t| far(t.center(), center));
        for t in &foes {
            mind.seen.retain(|s| s.id != t.id);
            mind.seen.push(Seen { id: t.id, at: t.center(), tick });
        }
        // Забываем старое, погибших (о них сообщает лента) и пустые места.
        mind.seen.retain(|s| {
            let now = s.tick == tick;
            let alive = self.get(s.id).is_some_and(|t| t.alive);
            now || alive && tick - s.tick < MEMORY && !(eye.covers(s.at) && far(s.at, center) < 2 * TILE)
        });
        let mut lost: Vec<&Seen> = mind.seen.iter().filter(|s| s.tick != tick).collect();
        lost.sort_by_key(|s| far(s.at, center));

        // ------------------------------------------------------------ карта
        let half = SIDE as i32 / 2;
        let mut mark = |layer: usize, c: Cell| {
            let (x, y) = (c.0 - here.0 + half, c.1 - here.1 + half);
            if (0..SIDE as i32).contains(&x) && (0..SIDE as i32).contains(&y) {
                grid[(layer * SIDE + y as usize) * SIDE + x as usize] = 1;
            }
        };
        let zone = self.zone();
        for y in here.1 - half..=here.1 + half {
            for x in here.0 - half..=here.0 + half {
                let t = self.map.tile(x, y);
                let layer = match t {
                    Tile::Brick | Tile::CrackedBrick | Tile::Heavy => Some(0),
                    Tile::Steel => Some(1),
                    Tile::Water => Some(2),
                    Tile::Bush => Some(3),
                    Tile::Barrel => Some(4),
                    Tile::Ramp => Some(6),
                    Tile::Mud => Some(7),
                    Tile::Repair => Some(8),
                    Tile::Bridge | Tile::Tunnel => Some(18),
                    _ if t.is_portal() => Some(9),
                    _ => None,
                };
                if let Some(l) = layer {
                    mark(l, (x, y));
                }
                if self.map.high(x, y) {
                    mark(5, (x, y));
                }
                let mid = (x * TILE + TILE / 2, y * TILE + TILE / 2);
                if self.points.iter().any(|p| p.covers(mid)) {
                    mark(16, (x, y));
                }
                if zone.as_ref().is_some_and(|z| !Self::in_zone(z, mid)) {
                    mark(17, (x, y));
                }
            }
        }
        let reach = |p: &&Pickup| Self::in_reach(&eye, p.x, p.y);
        let mut loot: Vec<&Pickup> = self.pickups.iter().filter(reach).collect();
        loot.sort_by_key(|p| far((p.x, p.y), center));
        loot.iter().for_each(|p| mark(10, cell((p.x, p.y))));
        foes.iter().for_each(|t| mark(11, cell(t.center())));
        lost.iter().for_each(|s| mark(12, cell(s.at)));
        let mut mates: Vec<&Tank> =
            self.tanks.iter().filter(|t| t.alive && t.id != me.id && !t.enemy_of(me.id, me.team)).collect();
        mates.sort_by_key(|t| far(t.center(), center));
        mates.iter().for_each(|t| mark(13, cell(t.center())));
        let mut shots: Vec<&Bullet> = self
            .bullets
            .iter()
            .filter(|b| me.enemy_of(b.owner, b.team) && eye.sees_any(&self.map, (b.x, b.y)))
            .collect();
        for b in &shots {
            mark(if matches!(b.dir, Dir::Left | Dir::Right) { 14 } else { 15 }, cell((b.x, b.y)));
        }
        self.flags.iter().for_each(|f| mark(16, cell(f.pos)));

        // ------------------------------------------------------------ числа
        let mut w = Facts(facts, 0);
        let own = me.team.index().unwrap_or(0);
        let carrying = self.flags.iter().any(|f| f.carrier == Some(me.id));
        let rel = |w: &mut Facts, p: (i32, i32), scale: f32| {
            w.put(((p.0 - center.0) as f32 / scale).clamp(-3.0, 3.0));
            w.put(((p.1 - center.1) as f32 / scale).clamp(-3.0, 3.0));
        };
        w.section(80, |w| {
            w.put(me.hp as f32 / (4 * UNIT) as f32);
            w.put(stats.hp as f32 / (4 * UNIT) as f32);
            w.flag(me.shield > 0);
            w.one(3, known(me.class));
            me.effects.iter().for_each(|e| w.put(*e as f32 / EFFECT as f32));
            w.put(me.ready_in() as f32 / 30.0);
            w.flag(me.ready_in() < EVERY);
            w.put(stats.range as f32 / 90.0);
            w.put(me.protection as f32 / PROTECTION as f32);
            w.put(me.kit.blocks as f32 / 4.0);
            w.flag(me.kit.site.is_some());
            w.one(5, Some(center.0.rem_euclid(TILE) as usize));
            w.one(5, Some(center.1.rem_euclid(TILE) as usize));
            w.one(4, Some(me.dir as usize));
            w.one(5, Some(mind.act.go as usize));
            w.flag(mind.last_pos == (me.x, me.y));
            w.flag(me.up);
            w.flag(self.map.on_ramp((me.x, me.y)));
            w.flag(carrying);
            w.one(5, Mode::ALL.iter().position(|m| *m == self.mode));
            w.flag(self.map.under((me.x, me.y)) == Tile::Bush);
            // Куда можно сдвинуться прямо сейчас.
            for d in Dir::ALL {
                let others = self.tanks.iter().filter(|t| t.alive && t.id != me.id);
                let at = ((me.x, me.y), me.up);
                w.flag(motion::advance(&self.map, at, d, others.map(|t| ((t.x, t.y), t.up))) != at);
            }
            let hit = mind.hit.filter(|h| tick - h.1 < SEC);
            w.one(4, hit.map(|h| h.0 as usize));
            w.put(self.tanks.iter().filter(|t| t.alive).count() as f32 / 14.0);
            w.put(foes.len() as f32 / 4.0);
            w.put(mates.len() as f32 / 4.0);
            if me.team != Team::Solo {
                w.put((self.score[own] as f32 - self.score[1 - own] as f32) / 10.0);
            } else {
                w.put(0.0);
            }
            // Добавлено позже остального, поэтому в конце раздела.
            w.put(me.gun.left as f32 / stats.burst as f32);
            w.flag(me.gun.jam);
            w.put(me.gun.left as f32 / 6.0);
            w.flag(mind.order.is_some());
            w.one(3, mind.call.map(|c| c as usize));
            w.flag(self.rules.slow_turn);
            w.one(4, me.pivot.map(|p| p.0 as usize));
            w.put(turning(me));
        });
        let shot = |t: &Tank| self.line_of_fire(me, t);
        w.section(4 * 27, |w| {
            for t in foes.iter().take(4) {
                w.section(27, |w| {
                    w.flag(true);
                    rel(w, t.center(), 40.0);
                    rel(w, t.center(), 6.0);
                    w.put(far(t.center(), center) as f32 / 50.0);
                    w.put(t.hp as f32 / (4 * UNIT) as f32);
                    w.flag(t.shield > 0);
                    w.flag(t.protection > 0);
                    w.one(4, Some(t.dir as usize));
                    w.one(3, known(t.class));
                    w.flag(t.up == me.up);
                    let line = shot(t);
                    w.one(4, line.map(|l| l.0 as usize));
                    w.flag(line.is_some_and(|l| l.1 <= stats.range + 2));
                    w.flag(line.is_some_and(|l| l.0 == me.dir && l.1 <= stats.range + 2));
                    // Стоит ли он на линии огня по нам.
                    w.flag(self.line_of_fire(t, me).is_some_and(|l| l.0 == t.dir));
                    w.put(turning(t));
                });
            }
        });
        w.section(2 * 5, |w| {
            for s in lost.iter().take(2) {
                w.flag(true);
                rel(w, s.at, 40.0);
                w.put((tick - s.tick) as f32 / MEMORY as f32);
                w.put(far(s.at, center) as f32 / 50.0);
            }
        });
        w.section(3 * 10, |w| {
            for t in mates.iter().take(3) {
                w.section(10, |w| {
                    w.flag(true);
                    rel(w, t.center(), 40.0);
                    w.put(t.hp as f32 / (4 * UNIT) as f32);
                    w.one(4, Some(t.dir as usize));
                    w.flag(self.flags.iter().any(|f| f.carrier == Some(t.id)));
                });
            }
        });
        let ahead = |b: &Bullet| {
            let ((dx, dy), (x, y)) = (b.dir.delta(), (center.0 - b.x, center.1 - b.y));
            (x * dx + y * dy, x * dy.abs() + y * dx.abs())
        };
        shots.sort_by_key(|b| {
            let (along, aside) = ahead(b);
            (along <= 0 || aside.abs() > 4, far((b.x, b.y), center))
        });
        w.section(4 * 11, |w| {
            for b in shots.iter().take(4) {
                w.section(11, |w| {
                    let (along, aside) = ahead(b);
                    w.flag(true);
                    rel(w, (b.x, b.y), 30.0);
                    w.one(4, Some(b.dir as usize));
                    w.flag(along > 0 && along <= b.range && aside.abs() <= TANK / 2);
                    w.put((along as f32 / b.speed as f32 / 20.0).clamp(-2.0, 2.0));
                    w.put(aside as f32 / 5.0);
                    w.put(b.damage as f32 / (2 * UNIT) as f32);
                });
            }
        });
        w.section(3 * 13, |w| {
            for p in loot.iter().take(3) {
                w.section(13, |w| {
                    w.flag(true);
                    rel(w, (p.x, p.y), 40.0);
                    w.flag(me.wants(p.kind));
                    w.one(9, Some(p.kind as usize));
                });
            }
        });

        // Маршруты: враг, добыча, прогулка, главная и вторая задачи режима.
        let (mut first, mut second) = self.objectives(i);
        if mind.order.is_some() {
            (first, second) = (mind.order, first);
        }
        let foe = foes.first().map(|t| t.center()).or(lost.first().map(|s| s.at)).map(cell);
        let hurt = me.hp * 2 <= stats.hp;
        let find = self.nearest_loot(i, 90, hurt).or_else(|| self.nearest_loot(i, 90, false));
        let goals = [foe, find, mind.wander, first, second];
        w.section(5 * 8, |w| {
            for (r, goal) in mind.routes.iter_mut().zip(goals) {
                w.section(8, |w| {
                    let Some(goal) = goal else {
                        *r = Route::default();
                        return;
                    };
                    let key = Some((here, me.up, goal));
                    if r.from != key || tick >= r.until {
                        let next = self.map.next_step(here, me.up, goal);
                        let dir = next.and_then(|n| {
                            Dir::ALL.into_iter().find(|d| d.delta() == (n.0 - here.0, n.1 - here.1))
                        });
                        *r = Route { from: key, until: tick + STALE, dir };
                    }
                    w.flag(true);
                    w.one(4, r.dir.map(|d| d as usize));
                    rel(w, (goal.0 * TILE + TILE / 2, goal.1 * TILE + TILE / 2), 60.0);
                    w.flag(goal == here);
                });
            }
        });
        w.section(2 * 5, |w| {
            for f in [own, 1 - own].iter().filter_map(|k| self.flags.get(*k)) {
                w.flag(f.at_home());
                w.flag(f.carrier.is_some());
                rel(w, f.pos, 80.0);
                w.flag(f.carrier.and_then(|id| self.get(id)).is_some_and(|t| t.team == me.team));
            }
        });
        w.section(5 * 5, |w| {
            for p in &self.points {
                let side = if own == 0 { -1.0 } else { 1.0 };
                w.put(match p.owner {
                    None => 0.1,
                    Some(o) if o == own => 1.0,
                    _ => -1.0,
                });
                w.put(p.view().progress as f32 / 100.0 * side);
                w.flag(p.contested);
                rel(w, p.center(), 80.0);
            }
        });
        w.section(4, |w| {
            if let Some(z) = zone {
                w.put((center.0 - z.x0 as i32) as f32 / 50.0);
                w.put((z.x1 as i32 - center.0) as f32 / 50.0);
                w.put((center.1 - z.y0 as i32) as f32 / 50.0);
                w.put((z.y1 as i32 - center.1) as f32 / 50.0);
            }
        });
        assert_eq!(w.1, FACTS);
        mind.last_pos = (me.x, me.y);
    }

    /// Середина клетки главной задачи.
    #[cfg(feature = "gym")]
    pub(super) fn main_goal(&self, i: usize) -> Option<(i32, i32)> {
        let order = self.tanks[i].bot.as_ref().and_then(|b| b.mind.as_ref()?.order);
        order.or(self.objectives(i).0).map(|(x, y)| (x * TILE + TILE / 2, y * TILE + TILE / 2))
    }

    /// Главная и вторая задачи режима. Всё это игроки видят на панели.
    fn objectives(&self, i: usize) -> (Option<Cell>, Option<Cell>) {
        let me = &self.tanks[i];
        let own = me.team.index().unwrap_or(0);
        if self.flags.len() == 2 {
            let (mine, theirs) = (&self.flags[own], &self.flags[1 - own]);
            // Чужой флаг уже везёт свой, а наш унесён: сдать не дадут, пока его
            // не отобьём. Иначе обе команды сидят по базам с чужими флагами.
            let held = theirs.carrier.and_then(|id| self.get(id)).is_some_and(|t| t.team == me.team);
            return match theirs.carrier == Some(me.id) {
                true => (Some(cell(mine.home)), Some(cell(mine.pos))),
                false if held && !mine.at_home() => (Some(cell(mine.pos)), Some(cell(theirs.pos))),
                false => (Some(cell(theirs.pos)), Some(cell(mine.pos))),
            };
        }
        if !self.points.is_empty() {
            let mut list: Vec<&ControlPoint> = self.points.iter().collect();
            // Сначала чужие и те, что отбирают, ближние вперёд.
            list.sort_by_key(|p| (p.owner == Some(own) && !p.shaken(), far(p.center(), me.center())));
            let at = |k: usize| list.get(k).map(|p: &&ControlPoint| p.middle(false));
            return (at(0), at(1));
        }
        if let Some(z) = self.zone_at(self.elapsed + 15 * SEC) {
            if !Self::in_zone(&z, me.center()) {
                return (Some(cell(self.zone_center)), None);
            }
        }
        (None, None)
    }
}
