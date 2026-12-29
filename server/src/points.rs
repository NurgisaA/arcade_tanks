//! Захват точек: круги, прогресс, очки.
//!
//! Прогресс точки — одно число: от −FULL (полностью у красных) до FULL (у
//! синих). Поэтому чужую точку нельзя взять, не пройдя через ноль — ничью.

use super::*;

/// Полный захват ничьей точки одним танком — 5 секунд; чужой — вдвое дольше.
const FULL: i32 = 150 * SPEED[1];
/// Скорость захвата за такт для 0, 1, 2 и 3+ танков в круге.
const SPEED: [i32; 4] = [0, 10, 15, 20];
/// С такой скоростью пустая точка возвращается к прежнему владельцу.
const ROLLBACK: i32 = 5;
/// Как часто точки приносят очки.
const INCOME: u32 = 2 * SEC;
/// Помощником считается тот, кто сделал хотя бы такую часть работы (1/HELP).
const HELP: i32 = 5;

pub(super) struct ControlPoint {
    /// Центр в половинах пикселя.
    pos2: (i32, i32),
    /// Индекс команды-владельца.
    pub(super) owner: Option<usize>,
    pub(super) value: i32,
    pub(super) contested: bool,
    /// Кто захватывает сейчас: индекс команды и вклад каждого танка.
    work: (usize, Vec<(u32, i32)>),
}

impl ControlPoint {
    pub(super) fn new(half: (u16, u16)) -> Self {
        let px2 = |v: u16| v as i32 * TILE + TILE - 1;
        Self { pos2: (px2(half.0), px2(half.1)), owner: None, value: 0, contested: false, work: (0, vec![]) }
    }

    pub(super) fn center(&self) -> (i32, i32) {
        (self.pos2.0 / 2, self.pos2.1 / 2)
    }

    /// Клетка в середине круга. Когда центр между клетками, `up` выбирает
    /// соседнюю: всегда брать левую значило бы подыгрывать красным или синим.
    pub(super) fn middle(&self, up: bool) -> (i32, i32) {
        let tile = |v: i32| (v + up as i32) / 2 / TILE;
        (tile(self.pos2.0), tile(self.pos2.1))
    }

    pub(super) fn covers(&self, (x, y): (i32, i32)) -> bool {
        let (dx, dy) = (2 * x - self.pos2.0, 2 * y - self.pos2.1);
        dx * dx + dy * dy <= 4 * POINT_RADIUS * POINT_RADIUS
    }

    pub(super) fn rename(&mut self, old: u32, new: u32) {
        self.work.1.iter_mut().filter(|w| w.0 == old).for_each(|w| w.0 = new);
    }

    /// К чему точка стремится, когда в круге никого.
    fn rest(&self) -> i32 {
        self.owner.map_or(0, |t| FULL * side(t))
    }

    /// Точка принадлежит команде, но прогресс убывает.
    pub(super) fn shaken(&self) -> bool {
        self.owner.is_some() && (self.contested || self.value != self.rest())
    }

    pub(super) fn view(&self) -> PointView {
        // Не показываем «100%», пока точка не взята.
        let progress = match self.value * 100 / FULL {
            p if self.owner.is_none() => p.clamp(-99, 99),
            p => p,
        };
        PointView {
            x2: self.pos2.0 as i16,
            y2: self.pos2.1 as i16,
            owner: team_of(self.owner),
            progress: progress as i8,
            contested: self.contested,
        }
    }
}

/// Знак прогресса команды.
fn side(team: usize) -> i32 {
    if team == 0 {
        -1
    } else {
        1
    }
}

fn team_of(index: Option<usize>) -> Team {
    index.map_or(Team::Solo, |i| [Team::Red, Team::Blue][i])
}

impl Game {
    pub(super) fn held(&self, team: usize) -> u16 {
        self.points.iter().filter(|p| p.owner == Some(team)).count() as u16
    }

    pub(super) fn points_tick(&mut self) {
        if !self.is_playing() {
            return;
        }
        // Команда без единой точки захватывает в полтора раза быстрее, иначе
        // после потери всего отыграться почти невозможно.
        let desperate = [0, 1].map(|t| self.held(t) == 0 && self.held(1 - t) > 0);
        for i in 0..self.points.len() {
            let p = &mut self.points[i];
            let mut inside = [vec![], vec![]];
            let counts = |t: &&Tank| t.alive && t.protection == 0 && !t.abandoned() && p.covers(t.center());
            for t in self.tanks.iter().filter(counts) {
                if let Some(team) = t.team.index() {
                    inside[team].push(t.id);
                }
            }
            p.contested = inside.iter().all(|l| !l.is_empty());
            if p.contested {
                continue;
            }
            let Some(team) = inside.iter().position(|l| !l.is_empty()) else {
                let rest = p.rest();
                p.value += (rest - p.value).clamp(-ROLLBACK, ROLLBACK);
                if p.value == rest {
                    p.work.1.clear();
                }
                continue;
            };
            let goal = FULL * side(team);
            if p.value == goal {
                continue;
            }
            let crew = &inside[team];
            let mut speed = SPEED[crew.len().min(3)];
            if desperate[team] {
                speed += speed / 2;
            }
            if p.work.0 != team {
                p.work = (team, vec![]);
            }
            for id in crew {
                match p.work.1.iter_mut().find(|w| w.0 == *id) {
                    Some(w) => w.1 += 1,
                    None => p.work.1.push((*id, 1)),
                }
            }
            let before = p.value * side(team);
            p.value += speed * side(team);
            if p.owner == Some(1 - team) && before + speed >= 0 {
                // Сначала точка становится ничьей и ровно на нуле.
                (p.owner, p.value) = (None, 0);
                self.events.push(Event::PointLost { point: i as u8, team: team_of(Some(1 - team)) });
            }
            if p.value * side(team) >= FULL {
                p.value = goal;
                let taken = p.owner.replace(team).is_none();
                let work = std::mem::take(&mut p.work.1);
                if taken {
                    self.reward(i, team, work);
                }
            }
        }
        if self.elapsed % INCOME == INCOME - 1 {
            // Сверх большинства точки очков не дают: отставший может догнать.
            let cap = control_majority(self.points.len());
            for t in 0..2 {
                self.score[t] += self.held(t).min(cap);
            }
        }
    }

    /// Точка взята: автором считается тот, кто сделал больше всех.
    fn reward(&mut self, point: usize, team: usize, mut work: Vec<(u32, i32)>) {
        work.retain(|w| self.index_of(w.0).is_some());
        work.sort_by_key(|w| (-w.1, w.0));
        let total: i32 = work.iter().map(|w| w.1).sum();
        let by = work.first().map_or(0, |w| w.0);
        for (id, part) in work {
            let Some(i) = self.index_of(id) else { continue };
            if id == by {
                self.tanks[i].captures += 1;
            } else if part * HELP >= total {
                self.tanks[i].assists += 1;
            }
        }
        // В рейтинг идёт лишь первый за раунд захват точки игроком: отдавать
        // и забирать одну и ту же бессмысленно. Имя переживает перезаход.
        let mark = (self.name(by), point);
        let first = !self.credited.contains(&mark);
        if first {
            self.credited.push(mark);
        }
        self.events.push(Event::PointTaken { by, point: point as u8, team: team_of(Some(team)), first });
        self.roster_dirty = true;
    }
}
