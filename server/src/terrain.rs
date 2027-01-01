//! Особые клетки карты и места появления.

use super::*;

/// Тактов на ремонтной клетке за одно очко здоровья.
const MEND: u32 = 2 * SEC;
/// Взрыв бочки: радиус в пикселях и урон.
pub(super) const BLAST: i32 = 12;
const BLAST_DAMAGE: u8 = 2 * UNIT;
/// Возле точки, к которой враг ближе этого, не появляются.
const SAFE: i32 = 40;
/// Насколько дальше границы круга появляются танки, в пикселях.
const RING: i32 = 6 * TILE;

impl Game {
    /// Портал, ремонт: всё, что делает клетка под стоящим на ней танком.
    pub(super) fn terrain_tick(&mut self, i: usize) {
        let t = &self.tanks[i];
        let (x, y) = t.center();
        let (tx, ty) = (x.div_euclid(TILE), y.div_euclid(TILE));
        let tile = self.map.tile(tx, ty);

        if !tile.is_portal() {
            self.tanks[i].ported = false;
        } else if !t.ported {
            let exit = self.map.index(tx, ty).and_then(|at| self.map.portal_exit(at));
            if let Some(to) = exit.map(|(ex, ey)| (ex * TILE, ey * TILE)) {
                self.teleport(i, (tx * TILE, ty * TILE), to);
            }
        }

        let t = &mut self.tanks[i];
        if tile != Tile::Repair || t.reveal > 0 || t.hp >= t.class.stats().hp {
            t.mend = 0;
            return;
        }
        t.mend += 1;
        if t.mend >= MEND {
            (t.mend, t.hp) = (0, (t.hp + UNIT).min(t.class.stats().hp));
            self.add_fx(FxKind::Pickup, x, y);
        }
    }

    /// Выход занят — ждём, но с тем, кто сам ждёт на выходе, меняемся местами:
    /// иначе двое встречных застряли бы навсегда.
    fn teleport(&mut self, i: usize, from: (i32, i32), to: (i32, i32)) {
        let me = self.tanks[i].id;
        let at_exit: Vec<usize> = (0..self.tanks.len())
            .filter(|k| {
                self.tanks[*k].alive && self.tanks[*k].id != me && self.tanks[*k].overlaps(to.0, to.1)
            })
            .collect();
        let waits = |t: &Tank| {
            let (x, y) = t.center();
            !t.ported && (x.div_euclid(TILE) * TILE, y.div_euclid(TILE) * TILE) == to
        };
        match at_exit[..] {
            [] => {}
            [k] if waits(&self.tanks[k]) => {
                let t = &mut self.tanks[k];
                (t.x, t.y, t.ported) = (from.0, from.1, true);
                t.up = self.map.high(from.0 / TILE, from.1 / TILE);
            }
            _ => return,
        }
        let t = &mut self.tanks[i];
        (t.x, t.y, t.ported) = (to.0, to.1, true);
        t.up = self.map.high(to.0 / TILE, to.1 / TILE);
        for (x, y) in [from, to] {
            self.add_fx(FxKind::Pickup, x + TANK / 2, y + TANK / 2);
        }
    }

    /// Бочка взрывается: задевает врагов стрелявшего, сносит кирпич рядом и
    /// подрывает соседние бочки.
    pub(super) fn explode(&mut self, at: usize, owner: u32, team: Team) {
        let mut queue = vec![at];
        while let Some(at) = queue.pop() {
            if self.map.tiles[at] != Tile::Barrel {
                continue; // уже взорвалась
            }
            self.set_tile(at, Tile::Floor);
            let (tx, ty) = (at as i32 % self.map.w, at as i32 / self.map.w);
            let (x, y) = (tx * TILE + TILE / 2, ty * TILE + TILE / 2);
            self.add_fx(FxKind::Explosion, x, y);
            for (nx, ny) in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (tx + dx, ty + dy))) {
                let Some(near) = self.map.index(nx, ny) else { continue };
                match self.map.tiles[near] {
                    Tile::Barrel => queue.push(near),
                    Tile::Brick | Tile::CrackedBrick => self.set_tile(near, Tile::Floor),
                    Tile::Heavy => self.set_tile(near, Tile::Brick),
                    _ => {}
                }
            }
            for i in 0..self.tanks.len() {
                let (cx, cy) = self.tanks[i].center();
                let close = (cx - x).pow(2) + (cy - y).pow(2) <= BLAST * BLAST;
                if close && self.tanks[i].alive && self.tanks[i].enemy_of(owner, team) {
                    self.damage(i, Some(owner), BLAST_DAMAGE);
                }
            }
        }
    }

    // ------------------------------------------------------------ появление

    /// Место для танка: у своей точки, в зоне появления, на своей стороне — а
    /// если везде тесно, то где получится. Из нескольких мест берётся то, что
    /// дальше от врагов.
    pub(super) fn spawn_place(&mut self, i: usize) -> Option<(i32, i32)> {
        let own = self.tanks[i].team.index();
        let held = own.map_or(vec![], |t| self.safe_points(i, t));
        let zone = self.map.spawns[own.unwrap_or(2)].clone();
        let bases = self.map.bases;
        let anywhere = |g: &mut Self| (g.rng.gen_range(0..g.map.w), g.rng.gen_range(0..g.map.h));

        if !held.is_empty() {
            let found = self.best_place(i, 200, |g| {
                let (cx, cy) = held[g.rng.gen_range(0..held.len())];
                let r = POINT_RADIUS + RING;
                let (dx, dy) = (g.rng.gen_range(-r..=r), g.rng.gen_range(-r..=r));
                (dx * dx + dy * dy <= r * r).then(|| ((cx + dx).div_euclid(TILE), (cy + dy).div_euclid(TILE)))
            });
            if found.is_some() {
                return found;
            }
        }
        if !zone.is_empty() {
            let found = self.best_place(i, 200, |g| {
                let (x, y) = zone[g.rng.gen_range(0..zone.len())];
                Some((x as i32, y as i32))
            });
            if found.is_some() {
                return found;
            }
        }
        if let Some(own) = own {
            let found = self.best_place(i, 400, |g| {
                let (x, y) = anywhere(g);
                let dist = |(bx, by): (i32, i32)| (bx - x).abs() + (by - y).abs();
                (dist(bases[own]) * 2 <= dist(bases[1 - own])).then_some((x, y))
            });
            if found.is_some() {
                return found;
            }
        }
        self.best_place(i, 600, |g| Some(anywhere(g)))
    }

    /// Центры точек команды, рядом с которыми сейчас нет врагов.
    fn safe_points(&self, i: usize, team: usize) -> Vec<(i32, i32)> {
        let me = &self.tanks[i];
        let foes = || self.tanks.iter().filter(|t| t.alive && t.enemy_of(me.id, me.team));
        let calm = |c: (i32, i32)| {
            foes().all(|t| {
                let (x, y) = t.center();
                (x - c.0).abs().max((y - c.1).abs()) > SAFE
            })
        };
        let own = self.points.iter().filter(|p| p.owner == Some(team) && !p.shaken());
        own.map(ControlPoint::center).filter(|c| calm(*c)).collect()
    }

    /// Самое далёкое от врагов из первых подходящих мест.
    fn best_place(
        &mut self,
        i: usize,
        attempts: usize,
        mut pick: impl FnMut(&mut Self) -> Option<(i32, i32)>,
    ) -> Option<(i32, i32)> {
        let (id, team) = (self.tanks[i].id, self.tanks[i].team);
        let (mut best, mut candidates) = (None, 0);
        for _ in 0..attempts {
            let Some((tx, ty)) = pick(self) else { continue };
            let (x, y) = (tx * TILE, ty * TILE);
            let free =
                self.map.reachable(tx, ty) && self.map.tank_fits(x, y) && !self.map.tile(tx, ty).is_portal();
            // Не прямо в круге точки: иначе её было бы не отбить.
            let on_point = self.points.iter().any(|p| p.covers((x + TANK / 2, y + TANK / 2)));
            if !free || on_point || self.tanks.iter().any(|t| t.alive && t.overlaps(x, y)) {
                continue;
            }
            let foes = self.tanks.iter().filter(|t| t.alive && t.enemy_of(id, team));
            let danger = foes.map(|t| (t.x - x).abs() + (t.y - y).abs()).min().unwrap_or(i32::MAX);
            if best.is_none_or(|(d, _)| danger > d) {
                best = Some((danger, (x, y)));
            }
            candidates += 1;
            if candidates == 8 {
                break;
            }
        }
        best.map(|(_, at)| at)
    }
}
