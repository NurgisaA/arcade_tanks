//! Метки для команды: «атакуем», «нужна помощь», «держим».
//!
//! Место выбирает сервер по положению танка: клиент называет только вид метки,
//! поэтому указать на невидимого врага нельзя.

use super::bots::{BotBrain, Role};
use super::*;

/// Сколько тактов на метку откликаются боты.
const ACTIVE: u32 = 10 * SEC;
/// Из скольких ботов команды один едет по метке: остальные заняты своим делом.
const SHARE: usize = 3;
/// Дальше стольких клеток вперёд «атакуем» не показывает.
const REACH: i32 = 12;
/// Ближе стольких клеток бот уже «приехал».
const ARRIVED: i32 = 3;

type Point = (i32, i32);

pub(super) struct Call {
    pub(super) by: u32,
    team: Team,
    call: TeamCall,
    pos: Point,
    until: u32,
    /// Кто уже приехал: за одну метку награждают один раз.
    #[cfg(feature = "gym")]
    met: Vec<u32>,
}

impl Game {
    pub fn call(&mut self, id: u32, call: TeamCall) {
        let Some(me) = self.get(id).filter(|t| t.alive && t.team != Team::Solo) else { return };
        let team = me.team;
        let pos = if call == TeamCall::Attack { self.aim(me) } else { me.center() };
        self.calls.retain(|c| c.by != id);
        self.calls.push(Call {
            by: id,
            team,
            call,
            pos,
            until: self.tick + ACTIVE,
            #[cfg(feature = "gym")]
            met: vec![],
        });
        self.events.push(Event::Call { by: id, call, pos });
    }

    /// Куда «атакуем»: видимый враг впереди, а если его нет — место по курсу.
    fn aim(&self, me: &Tank) -> Point {
        let (c, (dx, dy)) = (me.center(), me.dir.delta());
        let ahead = |p: Point| {
            let (x, y) = (p.0 - c.0, p.1 - c.1);
            let (along, aside) = (x * dx + y * dy, (x * dy).abs() + (y * dx).abs());
            (along > 0 && aside <= along).then_some(along + aside)
        };
        let foes = self.tanks.iter().filter(|t| t.alive && t.enemy_of(me.id, me.team));
        let seen = foes.filter(|t| self.sees(me, t)).map(Tank::center);
        if let Some((_, p)) = seen.filter_map(|p| ahead(p).map(|d| (d, p))).min() {
            return p;
        }
        let (tx, ty) = (c.0.div_euclid(TILE), c.1.div_euclid(TILE));
        let cells = (1..=REACH).map(|k| (tx + dx * k, ty + dy * k));
        let open = cells.take_while(|(x, y)| !matches!(self.map.tile(*x, *y), Tile::Steel));
        let last = open.filter(|(x, y)| !self.map.tile(*x, *y).blocks_tank()).last();
        last.map_or(c, |(x, y)| (x * TILE + TILE / 2, y * TILE + TILE / 2))
    }

    pub(super) fn calls_tick(&mut self) {
        let tick = self.tick;
        self.calls.retain(|c| c.until > tick);
        for k in 0..self.calls.len() {
            // Просящий о помощи едет — метка едет с ним; погиб — помогать некому.
            if self.calls[k].call == TeamCall::Help {
                match self.get(self.calls[k].by).filter(|t| t.alive).map(Tank::center) {
                    Some(p) => self.calls[k].pos = p,
                    None => self.calls[k].until = tick,
                }
            }
        }
    }

    /// Клетка, куда боту ехать по метке; `None` — у него своё дело.
    pub(super) fn answer_call(&self, i: usize, brain: &BotBrain) -> Option<Point> {
        let me = &self.tanks[i];
        for c in self.calls.iter().rev().filter(|c| c.team == me.team && c.by != me.id) {
            let mine = self.worth(me, brain.role, c);
            let mates = || self.tanks.iter().filter(|t| t.team == c.team && t.id != me.id);
            let bots = 1 + mates().filter(|t| t.bot.is_some()).count();
            let better = mates()
                .filter_map(|t| Some((self.worth(t, t.bot.as_ref()?.role, c), t.id)))
                .filter(|o| o.0 > 0 && (o.0, me.id) > (mine, o.1));
            let near = distance(me, c) <= ARRIVED * TILE && c.call != TeamCall::Defend;
            if mine > 0 && !near && better.count() < bots.div_ceil(SHARE) {
                return Some((c.pos.0.div_euclid(TILE), c.pos.1.div_euclid(TILE)));
            }
        }
        None
    }

    /// Вид метки, которая зовёт бота в эту клетку.
    pub(super) fn called_to(&self, team: Team, (x, y): Point) -> Option<TeamCall> {
        let here =
            |c: &&Call| c.team == team && (c.pos.0.div_euclid(TILE), c.pos.1.div_euclid(TILE)) == (x, y);
        self.calls.iter().rev().find(here).map(|c| c.call)
    }

    /// Доехал ли танк до чужой метки впервые.
    #[cfg(feature = "gym")]
    pub(super) fn arrived(&mut self, id: u32) -> bool {
        let Some((team, at)) = self.get(id).filter(|t| t.alive).map(|t| (t.team, t.center())) else {
            return false;
        };
        let near = |c: &&mut Call| {
            let far = (at.0 - c.pos.0).abs() + (at.1 - c.pos.1).abs();
            c.team == team && c.by != id && far <= ARRIVED * TILE && !c.met.contains(&id)
        };
        self.calls.iter_mut().find(near).map(|c| c.met.push(id)).is_some()
    }

    /// Стоит ли ехать: важность метки минус дорога и минус то, что придётся
    /// бросить. Ноль и меньше — не стоит.
    fn worth(&self, t: &Tank, role: Role, c: &Call) -> i32 {
        if !t.alive || self.flags.iter().any(|f| f.carrier == Some(t.id)) {
            return 0;
        }
        let call = match c.call {
            TeamCall::Help => 60,
            TeamCall::Defend => 50,
            TeamCall::Attack => 45,
        };
        let busy = match role {
            Role::Retreat | Role::Carry | Role::Zone => return 0,
            // Одинокий защитник базы её ради атаки не бросит.
            Role::Defend if self.mode == Mode::Ctf && c.call == TeamCall::Attack => return 0,
            Role::Defend | Role::Intercept => 25,
            Role::Escort => 20,
            Role::Capture => 10,
            // Уже едет — не передумывает на полпути.
            Role::Answer => -15,
            _ => 0,
        };
        call - busy - distance(t, c) / (2 * TILE)
    }
}

fn distance(t: &Tank, c: &Call) -> i32 {
    let (x, y) = t.center();
    (x - c.pos.0).abs() + (y - c.pos.1).abs()
}
