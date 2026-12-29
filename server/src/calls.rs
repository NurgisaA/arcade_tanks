//! Метки для команды: «атакуем», «нужна помощь», «держим».
//!
//! Место выбирает сервер по положению танка: клиент называет только вид метки,
//! поэтому указать на невидимого врага нельзя.

use super::bots::{BotBrain, Role};
use super::*;

/// Сколько тактов на метку откликаются боты.
const ACTIVE: u32 = 10 * SEC;
/// Сколько ботов едет по одной метке: остальные заняты своим делом.
const HELPERS: usize = 2;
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
}

impl Game {
    pub fn call(&mut self, id: u32, call: TeamCall) {
        let Some(me) = self.get(id).filter(|t| t.alive && t.team != Team::Solo) else { return };
        let team = me.team;
        let pos = if call == TeamCall::Attack { self.aim(me) } else { me.center() };
        self.calls.retain(|c| c.by != id);
        self.calls.push(Call { by: id, team, call, pos, until: self.tick + ACTIVE });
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
        let seen = foes.filter(|t| self.sees(me, c, t)).map(Tank::center);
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
        let dist = |t: &Tank, c: &Call| {
            let (x, y) = t.center();
            (x - c.pos.0).abs() + (y - c.pos.1).abs()
        };
        // Флагоносец, отходящий и (для атаки) защитник базы не отвлекаются.
        let free = |t: &Tank, role: Role, c: &Call| {
            let carrying = self.flags.iter().any(|f| f.carrier == Some(t.id));
            let guard = role == Role::Defend && c.call == TeamCall::Attack;
            t.alive && t.team == c.team && !carrying && !guard && role != Role::Retreat
        };
        for c in self.calls.iter().rev().filter(|c| free(me, brain.role, c)) {
            let mine = (dist(me, c), me.id);
            let closer = self
                .tanks
                .iter()
                .filter(|t| t.bot.as_ref().is_some_and(|b| free(t, b.role, c)) && (dist(t, c), t.id) < mine);
            let near = mine.0 <= ARRIVED * TILE && c.call != TeamCall::Defend;
            if !near && closer.count() < HELPERS {
                return Some((c.pos.0.div_euclid(TILE), c.pos.1.div_euclid(TILE)));
            }
        }
        None
    }
}
