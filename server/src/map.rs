//! Карта: генерация, столкновения, поиск пути.

use protocol::motion::Ground;
use protocol::{MapData, Tile, Vision, TILE};
use rand::Rng;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

type Cell = (i32, i32);

pub struct Map {
    name: String,
    pub w: i32,
    pub h: i32,
    pub tiles: Vec<Tile>,
    pub bases: [(i32, i32); 2],
    /// Контрольные точки в половинах клетки (как в `MapData`).
    pub points: Vec<(u16, u16)>,
    /// Поднятые клетки; пусто — карта плоская.
    pub high: Vec<bool>,
    /// Зоны появления: красных, синих и общая.
    pub spawns: [Vec<(u16, u16)>; 3],
    /// Парные порталы — номера клеток.
    portals: Vec<(usize, usize)>,
    /// Обзор, который задумал автор карты.
    pub vision: Option<Vision>,
    /// Клетки, куда можно доехать: только там появляются танки и предметы.
    pub reach: Vec<bool>,
}

impl Map {
    pub fn empty(w: i32, h: i32) -> Self {
        let n = (w * h) as usize;
        let bases = [(2, h / 2), (w - 3, h - 1 - h / 2)];
        Self {
            name: "Случайная".into(),
            w,
            h,
            tiles: vec![Tile::Floor; n],
            bases,
            points: vec![],
            high: vec![],
            spawns: Default::default(),
            portals: vec![],
            vision: None,
            reach: vec![true; n],
        }
    }

    /// Готовая карта; данные уже прошли `validate`.
    pub fn from_data(d: &MapData) -> Self {
        let mut m = Self::empty(d.w as i32, d.h as i32);
        m.name = d.name.clone();
        m.vision = d.vision;
        m.tiles = d.tiles.clone();
        m.reach = d.reachable();
        m.points = d.points_or_auto();
        (m.high, m.spawns) = (d.high.clone(), d.spawns.clone());
        m.portals = (0..d.tiles.len()).filter_map(|i| Some((i, d.portal_exit(i)?))).collect();
        if let Some(b) = d.bases {
            m.bases = b.map(|(x, y)| (x as i32, y as i32));
        }
        m
    }

    pub fn data(&self) -> MapData {
        MapData {
            name: self.name.clone(),
            w: self.w as u16,
            h: self.h as u16,
            tiles: self.tiles.clone(),
            bases: Some(self.bases.map(|(x, y)| (x as u16, y as u16))),
            points: self.points.clone(),
            high: self.high.clone(),
            spawns: self.spawns.clone(),
            vision: self.vision,
        }
    }

    pub fn reachable(&self, tx: i32, ty: i32) -> bool {
        self.index(tx, ty).is_some_and(|i| self.reach[i])
    }

    pub fn index(&self, tx: i32, ty: i32) -> Option<usize> {
        ((0..self.w).contains(&tx) && (0..self.h).contains(&ty)).then(|| (ty * self.w + tx) as usize)
    }

    /// Клетка, куда ведёт портал.
    pub fn portal_exit(&self, at: usize) -> Option<(i32, i32)> {
        let (_, to) = self.portals.iter().find(|p| p.0 == at)?;
        Some((*to as i32 % self.w, *to as i32 / self.w))
    }

    pub fn tile_at_px(&self, x: i32, y: i32) -> Tile {
        self.tile(x.div_euclid(TILE), y.div_euclid(TILE))
    }

    pub fn set(&mut self, tx: i32, ty: i32, t: Tile) {
        if let Some(i) = self.index(tx, ty) {
            self.tiles[i] = t;
        }
    }

    /// Случайная карта, симметричная относительно центра: стороны равны.
    pub fn generate(w: i32, h: i32, rng: &mut impl Rng) -> Self {
        for _ in 0..200 {
            let mut m = Self::attempt(w, h, rng);
            if m.connected() {
                let data = m.data();
                (m.reach, m.points) = (data.reachable(), data.points_or_auto());
                return m;
            }
        }
        let mut m = Self::empty(w, h);
        m.points = m.data().points_or_auto();
        m
    }

    fn attempt(w: i32, h: i32, rng: &mut impl Rng) -> Self {
        let mut m = Self::empty(w, h);
        for _ in 0..w * h / 14 {
            let kind = match rng.gen_range(0..100) {
                0..=54 => Tile::Brick,
                55..=69 => Tile::Steel,
                70..=80 => Tile::Water,
                _ => Tile::Bush,
            };
            let (x, y) = (rng.gen_range(0..w), rng.gen_range(0..h));
            let (bw, bh) = match kind {
                Tile::Bush | Tile::Water => (rng.gen_range(2..=4), rng.gen_range(1..=3)),
                _ if rng.gen() => (rng.gen_range(1..=5), 1),
                _ => (1, rng.gen_range(1..=4)),
            };
            for ty in y..y + bh {
                for tx in x..x + bw {
                    m.set(tx, ty, kind);
                    m.set(w - 1 - tx, h - 1 - ty, kind);
                }
            }
        }
        for (i, (bx, by)) in m.bases.into_iter().enumerate() {
            for dy in -2..=2 {
                for dx in -2..=2i32 {
                    m.set(bx + dx, by + dy, Tile::Floor);
                }
            }
            // Кирпичная стенка перед флагом.
            let front = if i == 0 { 2 } else { -2 };
            for dy in -1..=1 {
                m.set(bx + front, by + dy, Tile::Brick);
            }
        }
        m
    }

    /// Все проходимые клетки (кирпич можно прострелить) связаны между собой.
    fn connected(&self) -> bool {
        let reach = self.data().reachable();
        self.tiles.iter().zip(reach).all(|(t, r)| r || matches!(t, Tile::Steel | Tile::Water))
    }

    /// Первая клетка кратчайшего пути; кирпич проходим, но «дорогой». `up` —
    /// уровень, на котором стоим сейчас. Это всегда соседняя клетка: в портал
    /// тоже въезжают.
    pub fn next_step(&self, from: Cell, up: bool, to: Cell) -> Option<Cell> {
        self.next_step_around(from, up, to, &[])
    }

    /// То же, но клетки `busy` заняты: их лучше объехать.
    pub fn next_step_around(&self, from: Cell, up: bool, to: Cell, busy: &[Cell]) -> Option<Cell> {
        let start = self.index(from.0, from.1)?;
        let dist = self.ways(to, busy, Some((start, up)))?;
        self.follow(&dist, start, up).map(|(j, _)| (j as i32 % self.w, j as i32 / self.w))
    }

    /// Длина дороги в клетках по земле; кирпич — крюк или стрельба.
    #[cfg(feature = "gym")]
    pub fn trip(&self, from: Cell, to: Cell) -> Option<i32> {
        let d = self.ways(to, &[], None)?[self.index(from.0, from.1)?][0];
        (d != u32::MAX).then_some(d as i32 / 4)
    }

    /// Где и на каком уровне оказывается вышедший из портала `exit`.
    fn landing(&self, exit: usize) -> (usize, bool) {
        (exit, self.high.get(exit) == Some(&true))
    }

    /// Соседи без порталов: `(клетка, уровень)`.
    fn beside(&self, i: usize, up: bool) -> impl Iterator<Item = (usize, bool)> + '_ {
        let (x, y) = (i as i32 % self.w, i as i32 / self.w);
        [(0, -1), (0, 1), (-1, 0), (1, 0)].into_iter().filter_map(move |(dx, dy)| {
            let to = (x + dx, y + dy);
            self.index(to.0, to.1).filter(|_| self.joined((x, y), to, up)).map(|j| (j, up))
        })
    }

    /// Самый дешёвый следующий шаг по расстояниям `dist`.
    fn follow(&self, dist: &[[u32; 2]], at: usize, up: bool) -> Option<(usize, bool)> {
        let cost = |(j, l): (usize, bool)| {
            // Въехал в портал — оказался у второго.
            let (j, l) = self.portals.iter().find(|p| p.0 == j).map_or((j, l), |p| self.landing(p.1));
            dist[j][l as usize]
        };
        if dist[at][up as usize] == 0 {
            return None;
        }
        // На пандусе открыты дороги обоих уровней.
        let ramp = self.tiles[at] == Tile::Ramp;
        let ways = [up, !up].into_iter().take(1 + ramp as usize).flat_map(|l| self.beside(at, l));
        ways.min_by_key(|n| cost(*n)).filter(|n| cost(*n) != u32::MAX)
    }

    /// Цена дороги до `to` от каждой клетки и уровня; до `until` — и хватит.
    fn ways(&self, to: Cell, busy: &[Cell], until: Option<(usize, bool)>) -> Option<Vec<[u32; 2]>> {
        let goal = self.index(to.0, to.1)?;
        let busy: Vec<usize> = busy.iter().filter_map(|c| self.index(c.0, c.1)).collect();
        // Ищем от цели к старту, поэтому рёбра обратные.
        let mut dist = vec![[u32::MAX; 2]; self.tiles.len()];
        let mut heap = BinaryHeap::new();
        for level in [false, true].into_iter().filter(|l| self.supports(to, *l)) {
            dist[goal][level as usize] = 0;
            heap.push(Reverse((0u32, goal, level)));
        }
        while let Some(Reverse((d, i, level))) = heap.pop() {
            // Соседей старта к этому времени уже посчитали.
            if until == Some((i, level)) {
                break;
            }
            if d > dist[i][level as usize] {
                continue;
            }
            // Пройти портал насквозь нельзя: на нём стоит лишь тот, кто из него
            // вышел, а значит, въехал во второй.
            let twin = self.portals.iter().find(|p| p.0 == i).map(|p| p.1);
            let entry = twin.unwrap_or(i);
            let levels = [level, !level].into_iter().take(1 + twin.is_some() as usize);
            let ramp = (self.tiles[i] == Tile::Ramp).then_some((i, !level));
            for (j, l) in levels.flat_map(|l| self.beside(entry, l)).chain(ramp) {
                let start = until.is_some_and(|u| u.0 == j);
                let cost = match self.tiles[j] {
                    t if !t.open() && !start => continue,
                    _ if j == i => 0, // сменили уровень на пандусе
                    Tile::Brick => 24,
                    Tile::CrackedBrick => 12,
                    Tile::Heavy => 48,
                    Tile::Mud => 7,
                    Tile::Road => 3,
                    _ => 4,
                };
                let cost = cost + if busy.contains(&j) { 30 } else { 0 };
                if d + cost < dist[j][l as usize] {
                    dist[j][l as usize] = d + cost;
                    heap.push(Reverse((d + cost, j, l)));
                }
            }
        }
        Some(dist)
    }
}

impl Ground for Map {
    /// За границей карты — сталь.
    fn tile(&self, tx: i32, ty: i32) -> Tile {
        self.index(tx, ty).map_or(Tile::Steel, |i| self.tiles[i])
    }

    fn high(&self, tx: i32, ty: i32) -> bool {
        self.index(tx, ty).is_some_and(|i| self.high.get(i) == Some(&true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

    #[test]
    fn generated_maps_are_connected_and_symmetric() {
        for seed in 0..50 {
            let m = Map::generate(32, 24, &mut StdRng::seed_from_u64(seed));
            assert!(m.connected());
            assert!(m.tiles.contains(&Tile::Brick));
            let rev: Vec<_> = m.tiles.iter().rev().copied().collect();
            assert_eq!(m.tiles, rev);
        }
    }

    #[test]
    fn path_goes_around_steel() {
        let mut m = Map::empty(5, 5);
        for y in 0..4 {
            m.set(2, y, Tile::Steel);
        }
        let mut p = (0, 0);
        for _ in 0..12 {
            p = m.next_step(p, false, (4, 0)).unwrap();
            assert_ne!(m.tile(p.0, p.1), Tile::Steel);
        }
        assert_eq!(p, (4, 0));
    }
}
