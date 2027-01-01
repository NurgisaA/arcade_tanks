//! Укрепления: любой танк ставит перед собой кирпичный блок.
//!
//! Стройка занимает секунду: танк стоит, не стреляет, а попадание её срывает.
//! Поставленный блок — обычный кирпич: его ломают выстрелы.

use super::*;

const CRATE: u8 = 2;
/// Механик ставит на кирпич ещё два блока, и стена становится тяжёлой.
const HEAVY_COST: u8 = 2;
pub(super) const BUILD: u32 = SEC;

/// Сколько блоков накапливается само, сколько можно унести с ящиками, за сколько
/// появляется новый и сколько своих стоит одновременно: лишний рассыпается.
pub(super) struct Limits {
    pub(super) stock: u8,
    pub(super) max: u8,
    refill: u32,
    pub(super) standing: usize,
}

pub(super) fn limits(class: Class) -> Limits {
    if class == Class::Mechanic {
        Limits { stock: 4, max: 6, refill: 5 * SEC, standing: 8 }
    } else {
        Limits { stock: 2, max: 4, refill: 12 * SEC, standing: 4 }
    }
}

/// Ближе стольких клеток к месту флага строить нельзя.
const FLAG_ROOM: i32 = 2;
/// Ближе стольких клеток к только что появившемуся врагу — тоже.
const SPAWN_ROOM: i32 = 3;

type Cell = (i32, i32);

pub(super) struct Kit {
    pub(super) blocks: u8,
    refill: u32,
    /// Просьба построить: сработает на ближайшем такте.
    pub(super) asked: bool,
    /// Где идёт стройка и сколько тактов осталось.
    pub(super) site: Option<(Cell, u32)>,
}

impl Kit {
    pub(super) fn new(mode: Mode, class: Class) -> Self {
        let blocks = if mode == Mode::Royale { 0 } else { limits(class).stock };
        Self { blocks, refill: 0, asked: false, site: None }
    }

    pub(super) fn add_crate(&mut self, class: Class) {
        self.blocks = (self.blocks + CRATE).min(limits(class).max);
    }

    /// Секунд до следующего блока; `None` — запас сам не растёт.
    pub(super) fn refill_s(&self, mode: Mode, class: Class) -> Option<u8> {
        let l = limits(class);
        let grows = mode != Mode::Royale && self.blocks < l.stock;
        grows.then(|| l.refill.saturating_sub(self.refill).div_ceil(SEC) as u8)
    }

    /// Готовность стройки в процентах.
    pub(super) fn progress(&self) -> Option<(Cell, u8)> {
        self.site.map(|(cell, left)| (cell, ((BUILD - left) * 100 / BUILD) as u8))
    }
}

impl Tank {
    /// Первая клетка перед танком, которой он не касается.
    pub(super) fn cell_ahead(&self, dir: Dir) -> Cell {
        let (cx, cy) = self.center();
        let (tx, ty) = (cx.div_euclid(TILE), cy.div_euclid(TILE));
        match dir {
            Dir::Up => (tx, self.y.div_euclid(TILE) - 1),
            Dir::Down => (tx, (self.y + TANK + TILE - 1).div_euclid(TILE)),
            Dir::Left => (self.x.div_euclid(TILE) - 1, ty),
            Dir::Right => ((self.x + TANK + TILE - 1).div_euclid(TILE), ty),
        }
    }
}

impl Game {
    /// Игрок просит поставить блок. Решает всё сервер на своём такте.
    pub fn build(&mut self, id: u32) {
        if let Some(t) = self.tanks.iter_mut().find(|t| t.id == id && t.bot.is_none()) {
            t.kit.asked = true;
        }
    }

    /// Почему танк не может строить в этой клетке.
    pub(super) fn build_refusal(&self, i: usize, (tx, ty): Cell) -> Option<&'static str> {
        let me = &self.tanks[i];
        if me.kit.blocks == 0 {
            return Some("Блоков нет");
        }
        let brick = matches!(self.map.tile(tx, ty), Tile::Brick | Tile::CrackedBrick);
        let fortify = brick && me.class == Class::Mechanic;
        if fortify && me.kit.blocks < HEAVY_COST {
            return Some("На усиление нужно два блока");
        }
        if self.flags.iter().any(|f| f.carrier == Some(me.id)) {
            return Some("С флагом строить нельзя");
        }
        let (x, y) = (tx * TILE, ty * TILE);
        let near = |(px, py): Cell, r: i32| {
            (px.div_euclid(TILE) - tx).abs().max((py.div_euclid(TILE) - ty).abs()) <= r
        };
        if self.flags.iter().any(|f| near(f.home, FLAG_ROOM) || near(f.pos, 0)) {
            return Some("Слишком близко к флагу");
        }
        let corners = [(0, 0), (TILE - 1, 0), (0, TILE - 1), (TILE - 1, TILE - 1)];
        if self.points.iter().any(|p| corners.iter().any(|(dx, dy)| p.covers((x + dx, y + dy)))) {
            return Some("На точке строить нельзя");
        }
        // Только о видимых врагах: отказ не должен выдавать спрятавшихся.
        let newborn = |t: &&Tank| t.alive && t.protection > 0 && t.enemy_of(me.id, me.team);
        let mut newborns = self.tanks.iter().filter(newborn);
        if newborns.any(|t| near(t.center(), SPAWN_ROOM) && self.sees(me, t)) {
            return Some("Враг только появился: подождите");
        }
        let busy = self.tanks.iter().any(|t| t.alive && t.overlaps(x, y));
        let loot = self.pickups.iter().any(|p| near((p.x, p.y), 0));
        // Через обрыв и из-под моста не строят.
        let (cx, cy) = me.center();
        let cell = (cx.div_euclid(TILE), cy.div_euclid(TILE));
        let apart = !self.map.joined(cell, (tx, ty), me.up);
        (!(self.map.tile(tx, ty) == Tile::Floor || fortify) || apart || busy || loot)
            .then_some("Здесь не построить")
    }

    /// Запас и стройка. Возвращает true, если танк занят и ничего другого
    /// в этот такт не делает.
    pub(super) fn build_tick(&mut self, i: usize) -> bool {
        let mode = self.mode;
        let t = &mut self.tanks[i];
        let l = limits(t.class);
        if mode != Mode::Royale && t.kit.blocks < l.stock {
            t.kit.refill += 1;
            if t.kit.refill >= l.refill {
                (t.kit.blocks, t.kit.refill) = (t.kit.blocks + 1, 0);
            }
        } else {
            t.kit.refill = 0;
        }

        let asked = std::mem::take(&mut t.kit.asked);
        if asked && t.kit.site.is_none() {
            let cell = t.cell_ahead(t.dir);
            if let Some(why) = self.build_refusal(i, cell) {
                self.events.push(Event::Denied { id: self.tanks[i].id, why });
                return false;
            }
            let t = &mut self.tanks[i];
            t.kit.site = Some((cell, BUILD));
            t.protection = 0; // строить под неуязвимостью нельзя, как и стрелять
        }

        let t = &mut self.tanks[i];
        let Some((cell, left)) = &mut t.kit.site else { return false };
        (t.turn, t.trigger) = (None, false);
        *left -= 1;
        if *left > 0 {
            return true;
        }
        let cell = *cell;
        t.kit.site = None;
        // За секунду всё могло измениться: проверяем заново.
        if let Some(why) = self.build_refusal(i, cell) {
            self.events.push(Event::Denied { id: self.tanks[i].id, why });
            return true;
        }
        // Проверка выше пропустила кирпич, только если его можно усилить.
        let fortify = self.map.tile(cell.0, cell.1) != Tile::Floor;
        let t = &mut self.tanks[i];
        t.kit.blocks -= if fortify { HEAVY_COST } else { 1 };
        t.tally.built += 1;
        t.reveal = REVEAL;
        let id = t.id;
        if let Some(at) = self.map.index(cell.0, cell.1).filter(|_| fortify) {
            self.set_tile(at, Tile::Heavy);
            self.add_fx(FxKind::Pickup, cell.0 * TILE + TILE / 2, cell.1 * TILE + TILE / 2);
            return true;
        }
        if self.built.iter().filter(|(owner, _)| *owner == id).count() >= l.standing {
            let oldest = self.built.iter().position(|(owner, _)| *owner == id);
            self.crumble(oldest.unwrap());
        }
        if let Some(at) = self.map.index(cell.0, cell.1) {
            self.set_tile(at, Tile::Brick);
            self.built.push((id, at));
            self.add_fx(FxKind::Pickup, cell.0 * TILE + TILE / 2, cell.1 * TILE + TILE / 2);
        }
        true
    }

    /// Меняет клетку и помнит об этом для клиентов. Разрушенный блок больше
    /// ничей.
    pub(super) fn set_tile(&mut self, at: usize, tile: Tile) {
        self.map.tiles[at] = tile;
        self.wear.remove(&at);
        self.changed_tiles.push((at as u16, tile));
        if tile == Tile::Floor {
            self.built.retain(|(_, b)| *b != at);
        }
    }

    fn crumble(&mut self, k: usize) {
        let at = self.built[k].1;
        self.set_tile(at, Tile::Floor);
        let (x, y) = (at as i32 % self.map.w, at as i32 / self.map.w);
        self.add_fx(FxKind::Hit, x * TILE + TILE / 2, y * TILE + TILE / 2);
    }

    /// Ушедший игрок уносит блоки с собой: перезаход не даёт лишних.
    pub(super) fn crumble_all(&mut self, id: u32) {
        while let Some(k) = self.built.iter().position(|(owner, _)| *owner == id) {
            self.crumble(k);
        }
    }
}
