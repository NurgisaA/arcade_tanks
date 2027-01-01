//! Командир: общий план ботов одной команды.
//!
//! Боты делятся тем, что видят, и действуют вместе: в захвате точек делят поле,
//! в командном бою бьют одну цель. Знает командир только то, что видит
//! хотя бы один его бот.

use super::bots::{BotBrain, Role};
use super::neural::Order;
use super::*;

/// Раз в столько тактов командир пересматривает план.
const REVIEW: u32 = SEC / 2;
/// Сколько тактов помнит, где видели врага.
const MEMORY: u32 = 3 * SEC;
type Cell = (i32, i32);

struct Spotted {
    id: u32,
    at: Cell,
    until: u32,
}

#[derive(Default)]
pub(super) struct Plan {
    seen: Vec<Spotted>,
    /// Кому из ботов какая точка.
    posts: Vec<(u32, usize)>,
    /// Общая цель в командном бою.
    focus: Option<u32>,
}

fn cell((x, y): (i32, i32)) -> Cell {
    (x.div_euclid(TILE), y.div_euclid(TILE))
}

fn far(a: Cell, b: Cell) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

impl Game {
    pub(super) fn squads_tick(&mut self) {
        // Во флаге общий план не помог: волны атак проигрывали одиночным рывкам
        // (355 побед против 475), поэтому там хватает ролей.
        if !matches!(self.mode, Mode::Teams | Mode::Control) || !self.is_playing() {
            return;
        }
        for (k, team) in [Team::Red, Team::Blue].into_iter().enumerate() {
            if (self.tick + k as u32 * REVIEW / 2).is_multiple_of(REVIEW) {
                let mut plan = std::mem::take(&mut self.plans[k]);
                self.review(&mut plan, team);
                self.plans[k] = plan;
            }
        }
    }

    fn review(&self, plan: &mut Plan, team: Team) {
        let tick = self.tick;
        let crew: Vec<&Tank> = self.tanks.iter().filter(|t| t.alive && t.team == team && t.obeys()).collect();
        for foe in self.tanks.iter().filter(|t| t.alive && t.team != team) {
            if crew.iter().any(|t| self.sees(t, foe)) {
                plan.seen.retain(|s| s.id != foe.id);
                plan.seen.push(Spotted { id: foe.id, at: cell(foe.center()), until: tick + MEMORY });
            }
        }
        plan.seen.retain(|s| s.until > tick && self.get(s.id).is_some_and(|t| t.alive));
        match self.mode {
            Mode::Control => self.plan_posts(plan, team, &crew),
            _ => {
                // Кого проще окружить: рядом больше своих, а здоровья меньше.
                let cost = |s: &&Spotted| {
                    let mut ways: Vec<i32> = crew.iter().map(|t| far(cell(t.center()), s.at)).collect();
                    ways.sort();
                    let near: i32 = ways.iter().take(3).sum();
                    let keep = if plan.focus == Some(s.id) { 12 } else { 0 };
                    near + 4 * self.get(s.id).map_or(0, |t| t.health() as i32) - keep
                };
                plan.focus = plan.seen.iter().min_by_key(cost).map(|s| s.id);
            }
        }
    }

    /// Точки: держать большинство, на спорные ехать хотя бы вдвоём.
    fn plan_posts(&self, plan: &mut Plan, team: Team, crew: &[&Tank]) {
        let own = team.index();
        let middle = |k: usize| cell(self.points[k].center());
        let foes = |k: usize| plan.seen.iter().filter(|s| far(s.at, middle(k)) <= 8).count();
        let mut left: Vec<&&Tank> = crew.iter().collect();
        let humans: Vec<Cell> = (self.tanks.iter())
            .filter(|t| t.alive && t.team == team && !t.obeys())
            .map(|t| cell(t.center()))
            .collect();
        let held = self.points.iter().filter(|p| p.owner == own).count();
        let enough = held * 2 > self.points.len();
        let mut jobs: Vec<(i32, usize, usize)> = (0..self.points.len())
            .map(|k| {
                let (p, danger) = (&self.points[k], foes(k));
                let way = left.iter().map(|t| far(cell(t.center()), middle(k))).min().unwrap_or(0);
                // Свою под ударом спасаем первой, чужую берём, спокойную стережёт один.
                let (rank, need) = match (p.owner == own, p.shaken() || danger > 0) {
                    (true, true) => (-30, 1 + danger),
                    (false, _) => (if enough { 10 } else { -10 }, 2.max(1 + danger)),
                    (true, false) => (30, 0),
                };
                let here = humans.iter().filter(|h| far(**h, middle(k)) <= 5).count();
                (rank + way, k, need.min(3).saturating_sub(here))
            })
            .collect();
        jobs.sort();
        let old = std::mem::take(&mut plan.posts);
        let mut send = |k: usize, left: &mut Vec<&&Tank>| {
            let key = |t: &&&Tank| {
                let keep = if old.contains(&(t.id, k)) { 8 } else { 0 };
                (far(cell(t.center()), middle(k)) - keep, t.id)
            };
            if let Some(best) = left.iter().enumerate().min_by_key(|(_, t)| key(t)).map(|(i, _)| i) {
                plan.posts.push((left.remove(best).id, k));
            }
        };
        for (_, k, need) in &jobs {
            (0..*need).for_each(|_| send(*k, &mut left));
        }
        // Остальные — по одному: сначала туда, где горячее.
        while !left.is_empty() && !jobs.is_empty() {
            jobs.iter().for_each(|(_, k, _)| send(*k, &mut left));
        }
    }

    // ------------------------------------------------------------ что узнаёт бот

    fn plan(&self, me: &Tank) -> Option<&Plan> {
        self.plans.get(me.team.index()?)
    }

    pub(super) fn ordered_post(&self, me: &Tank) -> Option<usize> {
        self.plan(me)?.posts.iter().find(|(id, _)| *id == me.id).map(|p| p.1)
    }

    /// Враг, о котором сообщили свои: общая цель или ближайший.
    pub(super) fn reported_foe(&self, me: &Tank, within: i32) -> Option<Cell> {
        let plan = self.plan(me)?;
        let here = cell(me.center());
        let known = plan.seen.iter().filter(|s| far(s.at, here) <= within);
        known.min_by_key(|s| (plan.focus != Some(s.id), far(s.at, here))).map(|s| s.at)
    }

    /// Приказ нейроботу: своё срочное дело, потом метка товарища, потом план
    /// командира. `None` — обычная цель режима.
    pub(super) fn order(&self, i: usize, brain: &mut BotBrain) -> Order {
        let me = &self.tanks[i];
        let none = Order::default();
        // Метка уже на примете — прежняя роль важна при сравнении с другими.
        let role = std::mem::replace(&mut brain.role, Role::Hunt);
        if me.team == Team::Solo || !self.is_playing() {
            return none;
        }
        if self.flags.iter().any(|f| f.carrier == Some(me.id)) {
            brain.role = Role::Carry;
            return none;
        }
        if role == Role::Answer {
            brain.role = role;
        }
        if let Some(goal) = self.answer_call(i, brain) {
            brain.role = Role::Answer;
            return (Some(goal), self.called_to(me.team, goal));
        }
        brain.role = Role::Hunt;
        if brain.alone {
            return none;
        }
        let goal = match self.mode {
            Mode::Teams => self.reported_foe(me, i32::MAX),
            Mode::Control => self.ordered_post(me).map(|k| self.points[k].middle(false)),
            _ => None,
        };
        (goal, None)
    }

    // ------------------------------------------------------------ уступить дорогу

    /// Клетки, где стоят свои: их объезжают.
    pub(super) fn parked_mates(&self, me: &Tank) -> Vec<Cell> {
        let here = cell(me.center());
        let still =
            |t: &&Tank| t.alive && t.id != me.id && t.team == me.team && t.up == me.up && t.want.is_none();
        let list = self.tanks.iter().filter(still).map(|t| cell(t.center()));
        list.filter(|c| me.team != Team::Solo && far(*c, here) <= 6 && *c != here).collect()
    }

    /// Стоим на пути своего флагоносца — отъезжаем в сторону.
    pub(super) fn make_way(&self, me: &Tank) -> Option<Dir> {
        let boss = self.flags.iter().find_map(|f| self.get(f.carrier?))?;
        if boss.id == me.id || boss.team != me.team || boss.up != me.up {
            return None;
        }
        let (dx, dy) = boss.want.unwrap_or(boss.dir).delta();
        let (x, y) = (me.x - boss.x, me.y - boss.y);
        let (along, aside) = (x * dx + y * dy, x * dy.abs() + y * dx.abs());
        if !(0..=3 * TILE).contains(&along) || aside.abs() >= TANK {
            return None;
        }
        let mut sides = if dx != 0 { [Dir::Up, Dir::Down] } else { [Dir::Left, Dir::Right] };
        if aside > 0 {
            sides.reverse(); // в ту сторону, куда уже сдвинуты
        }
        let ahead = Dir::ALL.into_iter().find(|d| d.delta() == (dx, dy));
        sides.into_iter().chain(ahead).find(|d| {
            let others = self.tanks.iter().filter(|t| t.alive && t.id != me.id).map(|t| ((t.x, t.y), t.up));
            let at = ((me.x, me.y), me.up);
            motion::advance(&self.map, at, *d, others) != at
        })
    }
}

impl Tank {
    /// Слушает командира. Лёгкие боты играют сами.
    fn obeys(&self) -> bool {
        self.bot.as_ref().is_some_and(BotBrain::obeys)
    }
}
