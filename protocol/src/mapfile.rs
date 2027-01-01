//! Карты: данные, текстовый формат и проверка.
//!
//! Проверка общая: клиент предупреждает автора заранее, а сервер повторяет её
//! для всего, что прислали по сети.

use crate::motion::Ground;
use crate::{clean_text, Mode, Tile, Vision, POINT_RADIUS, TILE};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MAP_W: std::ops::RangeInclusive<u16> = 16..=120;
pub const MAP_H: std::ops::RangeInclusive<u16> = 12..=90;
pub const MAX_MAP_NAME: usize = 20;
/// Меньше проходимых клеток — играть негде.
const MIN_OPEN: usize = 80;
pub const MAX_POINTS: usize = 5;
/// Наименьшие расстояния в клетках: между точками и от точки до базы.
const POINT_GAP: i32 = 10;
const BASE_GAP: i32 = 8;
/// С такой площади случайные места получают пять точек вместо трёх.
const BIG_AREA: i32 = 4000;
/// Клеток в одной зоне появления.
pub const MAX_SPAWNS: usize = 200;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct MapData {
    pub name: String,
    pub w: u16,
    pub h: u16,
    pub tiles: Vec<Tile>,
    /// Клетки баз красных и синих. Без них нельзя играть в захват флага.
    pub bases: Option<[(u16, u16); 2]>,
    /// Контрольные точки: ни одной, три или пять. Координаты — в половинах
    /// клетки, чтобы средняя точка могла стоять ровно посередине карты.
    pub points: Vec<(u16, u16)>,
    /// Какие клетки подняты; пусто — карта плоская.
    pub high: Vec<bool>,
    /// Клетки появления: красных, синих и общие (для режимов без команд).
    pub spawns: [Vec<(u16, u16)>; 3],
    /// Какой обзор задумал автор; `None` — без разницы.
    #[serde(default)]
    pub vision: Option<Vision>,
}

/// Размер случайной карты.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Small, Size::Medium, Size::Large];

    pub fn title(self) -> &'static str {
        match self {
            Size::Small => "малая",
            Size::Medium => "средняя",
            Size::Large => "большая",
        }
    }
    pub fn dims(self) -> (u16, u16) {
        match self {
            Size::Small => (36, 27),
            Size::Medium => (56, 42),
            Size::Large => (84, 62),
        }
    }
    pub fn default_for(mode: Mode) -> Self {
        if mode == Mode::Royale {
            Size::Large
        } else {
            Size::Medium
        }
    }
}

/// Что выбрал создатель комнаты.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum MapChoice {
    Random(Size),
    /// Карта из папки сервера, по названию.
    Server(String),
    /// Карта с компьютера игрока.
    Custom(MapData),
}

/// На какую карту нужно взглянуть до начала игры.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
pub enum MapRef {
    /// Текущая карта комнаты; версия растёт с каждой новой картой.
    Room {
        room: u32,
        version: u32,
    },
    Server(String),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct MapInfo {
    pub name: String,
    pub w: u16,
    pub h: u16,
    pub flags: bool,
}

impl MapData {
    pub fn info(&self) -> MapInfo {
        MapInfo { name: self.name.clone(), w: self.w, h: self.h, flags: self.bases.is_some() }
    }

    /// Разбор текстового файла. Строки `name: …` и `vision: team` (или `own`)
    /// необязательны, `;` — комментарий.
    pub fn parse(text: &str, default_name: &str) -> Result<Self, String> {
        let mut name = default_name.to_string();
        let mut vision = None;
        let mut rows: Vec<Vec<char>> = vec![];
        let mut relief: Option<Vec<Vec<char>>> = None;
        for line in text.lines() {
            let line = line.trim_end();
            if line.starts_with(';') || (rows.is_empty() && line.is_empty()) {
                continue;
            }
            if line == "high:" && relief.is_none() {
                relief = Some(vec![]);
                continue;
            }
            if let Some(v) = line.strip_prefix("vision:").filter(|_| rows.is_empty()) {
                vision = Some(match v.trim() {
                    "team" => Vision::Team,
                    "own" => Vision::Own,
                    v => return Err(format!("vision: бывает team или own, а не «{v}»")),
                });
                continue;
            }
            match line.strip_prefix("name:") {
                Some(n) if rows.is_empty() => name = n.to_string(),
                _ => relief.as_mut().unwrap_or(&mut rows).push(line.chars().collect()),
            }
        }
        while rows.last().is_some_and(Vec::is_empty) {
            rows.pop();
        }
        let w = rows.iter().map(Vec::len).max().unwrap_or(0);
        if w > *MAP_W.end() as usize || rows.len() > *MAP_H.end() as usize {
            return Err(size_error(w, rows.len()));
        }
        let mut tiles = Vec::with_capacity(w * rows.len());
        let (mut red, mut blue) = (vec![], vec![]);
        let mut marks: [Vec<(u16, u16)>; MAX_POINTS] = Default::default();
        let mut spawns: [Vec<(u16, u16)>; 3] = Default::default();
        for (y, row) in rows.iter().enumerate() {
            for x in 0..w {
                tiles.push(match row.get(x).copied().unwrap_or('.') {
                    '.' | ' ' => Tile::Floor,
                    '#' => Tile::Brick,
                    '@' => Tile::Steel,
                    '~' => Tile::Water,
                    '*' => Tile::Bush,
                    '=' => Tile::Road,
                    ',' => Tile::Mud,
                    '/' => Tile::Ramp,
                    'o' => Tile::Barrel,
                    '+' => Tile::Repair,
                    'x' => Tile::PortalA,
                    'y' => Tile::PortalB,
                    'z' => Tile::PortalC,
                    '%' => Tile::Bridge,
                    '&' => Tile::Tunnel,
                    c @ ('r' | 'b' | 's') => {
                        let zone = "rbs".find(c).unwrap();
                        spawns[zone].push((x as u16, y as u16));
                        Tile::Floor
                    }
                    c @ ('R' | 'B') => {
                        let list = if c == 'R' { &mut red } else { &mut blue };
                        list.push((x as u16, y as u16));
                        Tile::Floor
                    }
                    c @ '1'..='5' => {
                        marks[c as usize - '1' as usize].push((x as u16, y as u16));
                        Tile::Floor
                    }
                    c => return Err(format!("строка {}, столбец {}: непонятный знак «{c}»", y + 1, x + 1)),
                });
            }
        }
        let bases = match (&red[..], &blue[..]) {
            ([], []) => None,
            ([r], [b]) => Some([*r, *b]),
            _ => return Err("нужна ровно одна база R и одна B (или ни одной)".into()),
        };
        let mut points = vec![];
        for (i, cells) in marks.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
            // Цифра занимает одну клетку или блок до 2×2: точка — в его центре.
            let (x0, y0) = cells[0];
            let (x1, y1) = cells[cells.len() - 1];
            let block = x1.wrapping_sub(x0) < 2 && y1 - y0 < 2;
            if !block || cells.len() != ((x1 - x0 + 1) * (y1 - y0 + 1)) as usize {
                return Err(format!("точка {} указана в разных местах", i + 1));
            }
            if points.len() != i {
                return Err(format!("точка {} есть, а точки {i} нет", i + 1));
            }
            points.push((x0 + x1, y0 + y1));
        }
        let (name, h) = (clean_text(&name, MAX_MAP_NAME), rows.len() as u16);
        let mut high = vec![];
        if let Some(mut relief) = relief {
            while relief.last().is_some_and(Vec::is_empty) {
                relief.pop();
            }
            if relief.len() > h as usize || relief.iter().any(|r| r.len() > w) {
                return Err("слой high: больше самой карты".into());
            }
            for (y, x) in (0..h as usize).flat_map(|y| (0..w).map(move |x| (y, x))) {
                high.push(match relief.get(y).and_then(|r| r.get(x)).copied().unwrap_or('.') {
                    '^' => true,
                    '.' | ' ' => false,
                    c => return Err(format!("слой high:, строка {}: непонятный знак «{c}»", y + 1)),
                });
            }
            if !high.contains(&true) {
                high.clear();
            }
        }
        let map = Self { name, w: w as u16, h, tiles, bases, points, high, spawns, vision };
        map.validate()?;
        Ok(map)
    }

    pub fn validate(&self) -> Result<(), String> {
        let (w, h) = (self.w as usize, self.h as usize);
        if !MAP_W.contains(&self.w) || !MAP_H.contains(&self.h) {
            return Err(size_error(w, h));
        }
        if self.tiles.len() != w * h {
            return Err("число клеток не совпадает с размером".into());
        }
        if self.name.is_empty() || self.name != clean_text(&self.name, MAX_MAP_NAME) {
            return Err("недопустимое название карты".into());
        }
        if !self.high.is_empty() && self.high.len() != self.tiles.len() {
            return Err("слой высот не совпадает с размером".into());
        }
        for (portal, sign) in [(Tile::PortalA, 'x'), (Tile::PortalB, 'y'), (Tile::PortalC, 'z')] {
            if !matches!(self.tiles.iter().filter(|t| **t == portal).count(), 0 | 2) {
                return Err(format!("порталов «{sign}» должно быть ровно два"));
            }
        }
        let reach = self.reachable();
        if reach.iter().filter(|r| **r).count() < MIN_OPEN {
            return Err(format!("слишком мало места: нужно хотя бы {MIN_OPEN} связанных клеток"));
        }
        if let Some([r, b]) = self.bases {
            let dist = r.0.abs_diff(b.0) + r.1.abs_diff(b.1);
            if dist < 10 {
                return Err("базы слишком близко друг к другу".into());
            }
            for (x, y) in [r, b] {
                let ok = x < self.w && y < self.h && {
                    let i = y as usize * w + x as usize;
                    reach[i] && self.tiles[i] == Tile::Floor
                };
                if !ok {
                    return Err("от одной базы нельзя доехать до другой".into());
                }
            }
        }
        if self.spawns[0].is_empty() != self.spawns[1].is_empty() {
            return Err("зоны появления нужны обеим командам: r и b".into());
        }
        if self.spawns.iter().any(|z| z.len() > MAX_SPAWNS) {
            return Err(format!("в зоне появления больше {MAX_SPAWNS} клеток"));
        }
        for &(x, y) in self.spawns.iter().flatten() {
            let i = y as usize * w + x as usize;
            if x >= self.w || y >= self.h || !reach[i] || self.tiles[i] != Tile::Floor {
                return Err(format!("из зоны появления не выехать: столбец {}, строка {}", x + 1, y + 1));
            }
        }
        if !matches!(self.points.len(), 0 | 3 | MAX_POINTS) {
            return Err("точек должно быть три или пять".into());
        }
        for (i, &(x, y)) in self.points.iter().enumerate() {
            let p = (x as i32, y as i32);
            if x > 2 * (self.w - 1) || y > 2 * (self.h - 1) || !self.roomy(&reach, p) {
                return Err(format!("к точке {} не подъехать", i + 1));
            }
            if self.points[..i].iter().any(|&(a, b)| gap2(p, (a as i32, b as i32)) < 2 * POINT_GAP) {
                return Err(format!("точка {} слишком близко к другой", i + 1));
            }
            let near = |b: &(u16, u16)| gap2(p, (2 * b.0 as i32, 2 * b.1 as i32)) < 2 * BASE_GAP;
            if self.bases.iter().flatten().any(near) {
                return Err(format!("точка {} слишком близко к базе", i + 1));
            }
        }
        Ok(())
    }

    /// Базы, а если их нет — стороны, у которых появляются команды.
    pub fn homes(&self) -> [(u16, u16); 2] {
        self.bases.unwrap_or([(2, self.h / 2), (self.w - 3, self.h - 1 - self.h / 2)])
    }

    /// Есть ли в круге точки (координаты — половины клетки) где развернуться:
    /// доступна хотя бы половина круга.
    fn roomy(&self, reach: &[bool], (px, py): (i32, i32)) -> bool {
        let (mut open, mut all) = (0, 0);
        let r = 2 * POINT_RADIUS / TILE;
        for y in (py - r).div_euclid(2)..=(py + r) / 2 {
            for x in (px - r).div_euclid(2)..=(px + r) / 2 {
                let (dx, dy) = (2 * x - px, 2 * y - py);
                if dx * dx + dy * dy <= r * r {
                    all += 1;
                    let inside = (0..self.w as i32).contains(&x) && (0..self.h as i32).contains(&y);
                    open += (inside && reach[(y * self.w as i32 + x) as usize]) as i32;
                }
            }
        }
        open * 2 >= all
    }

    /// Точки карты, а если автор их не поставил — подобранные самостоятельно:
    /// одна в центре, остальные парами, симметрично относительно сторон.
    pub fn points_or_auto(&self) -> Vec<(u16, u16)> {
        if !self.points.is_empty() {
            return self.points.clone();
        }
        let (w, h) = (self.w as i32, self.h as i32);
        let reach = self.reachable();
        // Симметрия карты: поворот, зеркало по горизонтали или по вертикали.
        let flips = [(true, true), (true, false), (false, true)];
        let image = |(fx, fy): (bool, bool), (x, y): (i32, i32)| {
            (if fx { 2 * (w - 1) - x } else { x }, if fy { 2 * (h - 1) - y } else { y })
        };
        let homes = self.homes().map(|(x, y)| (2 * x as i32, 2 * y as i32));
        let same = |f: &(bool, bool)| {
            let tile = |x: i32, y: i32| self.tiles[(y * w + x) as usize];
            let twin = |x, y| image(*f, (2 * x, 2 * y));
            let cell = |x, y| (tile(x, y), self.high(x, y));
            (self.bases.is_none() || image(*f, homes[0]) == homes[1])
                && (0..h).all(|y| (0..w).all(|x| cell(x, y) == cell(twin(x, y).0 / 2, twin(x, y).1 / 2)))
        };
        let flip = flips.into_iter().find(same).unwrap_or(flips[0]);
        let ways = homes.map(|(x, y)| self.distances(&reach, (x / 2, y / 2)));

        // Середина — на оси симметрии, как можно ближе к центру карты.
        let center = (w - 1, h - 1);
        let mut axis: Vec<(i32, i32)> = match flip {
            (true, true) => vec![center],
            (true, false) => (0..h).map(|y| (w - 1, 2 * y)).collect(),
            _ => (0..w).map(|x| (2 * x, h - 1)).collect(),
        };
        axis.push(center);
        axis.extend((0..w * h).map(|i| (2 * (i % w), 2 * (i / w))));
        let off_axis = |p: &(i32, i32)| image(flip, *p) != *p;
        let middle = axis
            .into_iter()
            .filter(|p| self.roomy(&reach, *p))
            .min_by_key(|p| (off_axis(p), gap2(*p, center)))
            .unwrap_or(center);

        let pairs = if w * h >= BIG_AREA { 2 } else { 1 };
        let mut list = vec![middle];
        // На тесной карте расстояния приходится уменьшать.
        for gap in [POINT_GAP, 7, 4, 1] {
            while list.len() < 1 + 2 * pairs {
                // Первая пара — у своих сторон, вторая — на ничейных флангах.
                let share = if list.len() == 1 { 34 } else { 47 };
                let score = |&p: &(i32, i32)| {
                    let q = image(flip, p);
                    let i = (p.1 / 2 * w + p.0 / 2) as usize;
                    let (own, foe) = (ways[0][i]?, ways[1][i]?);
                    let to = |list: &[(i32, i32)]| list.iter().map(|o| gap2(p, *o)).min().unwrap_or(0);
                    let near = to(&list).min(gap2(p, q));
                    let edge = p.0.min(p.1).min(2 * (w - 1) - p.0).min(2 * (h - 1) - p.1);
                    let fits = near >= 2 * gap
                        && to(&homes) >= 2 * gap.min(BASE_GAP)
                        && self.roomy(&reach, p)
                        && self.roomy(&reach, q);
                    let shift = (own * 100 / (own + foe).max(1) - share).abs();
                    fits.then_some((near.min(w.min(h)) + edge.min(10) - 2 * shift, p))
                };
                let cells = (0..w * h).filter(|i| self.tiles[*i as usize] == Tile::Floor);
                let best = cells.map(|i| (2 * (i % w), 2 * (i / w))).filter_map(|p| score(&p)).max();
                let Some((_, p)) = best else { break };
                let at = list.len() / 2;
                list.insert(at, p);
                list.insert(list.len() - at, image(flip, p));
            }
        }
        list.into_iter().map(|(x, y)| (x as u16, y as u16)).collect()
    }

    /// Длина пути в клетках от `from` (или ближайшей к ней доступной клетки).
    fn distances(&self, reach: &[bool], from: (i32, i32)) -> Vec<Option<i32>> {
        let w = self.w as i32;
        let cell = |i: usize| (i as i32 % w, i as i32 / w);
        let mut dist = vec![[None; 2]; reach.len()];
        let start = (0..reach.len()).filter(|i| reach[*i]).min_by_key(|i| gap2(cell(*i), from));
        let mut queue = std::collections::VecDeque::new();
        for up in start.into_iter().flat_map(|i| self.levels(i)) {
            dist[start.unwrap()][up as usize] = Some(0);
            queue.push_back((start.unwrap(), up));
        }
        while let Some((i, up)) = queue.pop_front() {
            for (j, to) in self.links(i, up) {
                if reach[j] && dist[j][to as usize].is_none() {
                    dist[j][to as usize] = dist[i][up as usize].map(|d: i32| d + 1);
                    queue.push_back((j, to));
                }
            }
        }
        dist.into_iter().map(|d| d.into_iter().flatten().min()).collect()
    }

    /// Куда можно попасть с уровня `up` клетки `i`: номер клетки и уровень.
    fn links(&self, i: usize, up: bool) -> impl Iterator<Item = (usize, bool)> + '_ {
        let w = self.w as i32;
        let (x, y) = (i as i32 % w, i as i32 / w);
        let near = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].into_iter().filter(move |&(nx, ny)| {
            (0..w).contains(&nx) && (0..self.h as i32).contains(&ny) && self.joined((x, y), (nx, ny), up)
        });
        let ramp = (self.tiles[i] == Tile::Ramp).then_some((i, !up));
        let portal = self.portal_exit(i).map(|j| (j, self.high.get(j) == Some(&true)));
        near.map(move |(nx, ny)| ((ny * w + nx) as usize, up)).chain(ramp).chain(portal)
    }

    /// Уровни клетки, снизу вверх.
    fn levels(&self, i: usize) -> impl Iterator<Item = bool> + '_ {
        let c = (i as i32 % self.w as i32, i as i32 / self.w as i32);
        [false, true].into_iter().filter(move |up| self.supports(c, *up))
    }

    pub fn portal_exit(&self, i: usize) -> Option<usize> {
        let t = self.tiles[i];
        t.is_portal().then(|| (0..self.tiles.len()).find(|j| *j != i && self.tiles[*j] == t))?
    }

    /// Самая большая связная область. Кирпич проходим: его можно прострелить.
    /// Появляются танки и предметы только в ней. Размеры должны быть верны.
    pub fn reachable(&self) -> Vec<bool> {
        let n = self.tiles.len();
        let mut area = vec![[0usize; 2]; n];
        let (mut best, mut best_size) = (0, 0);
        for start in 0..n {
            for level in self.levels(start) {
                if area[start][level as usize] != 0 || !self.tiles[start].open() {
                    continue;
                }
                let id = 2 * start + level as usize + 1;
                let (mut stack, mut size) = (vec![(start, level)], 0);
                area[start][level as usize] = id;
                while let Some((i, up)) = stack.pop() {
                    size += 1;
                    for (j, to) in self.links(i, up) {
                        if area[j][to as usize] == 0 && self.tiles[j].open() {
                            area[j][to as usize] = id;
                            stack.push((j, to));
                        }
                    }
                }
                if size > best_size {
                    (best, best_size) = (id, size);
                }
            }
        }
        area.into_iter().map(|a| best != 0 && a.contains(&best)).collect()
    }
}

fn gap2(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

fn size_error(w: usize, h: usize) -> String {
    format!(
        "размер {w}×{h}, а можно от {}×{} до {}×{}",
        MAP_W.start(),
        MAP_H.start(),
        MAP_W.end(),
        MAP_H.end()
    )
}

/// Папка с картами: в текущей папке, а если её нет — рядом с программой.
pub fn maps_dir() -> std::path::PathBuf {
    let here = std::path::PathBuf::from("maps");
    let near = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("maps")));
    match near {
        Some(dir) if !here.is_dir() && dir.is_dir() => dir,
        _ => here,
    }
}

/// Все карты `*.txt` из папки и ошибки в тех, что не загрузились.
pub fn load_dir(dir: &Path) -> (Vec<MapData>, Vec<String>) {
    let (mut maps, mut errors) = (Vec::<MapData>::new(), vec![]);
    let Ok(entries) = std::fs::read_dir(dir) else { return (maps, errors) };
    let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    files.retain(|p| p.extension().is_some_and(|e| e == "txt"));
    files.sort();
    for path in files.into_iter().take(200) {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() < 100_000);
        let text = if small {
            std::fs::read_to_string(&path).map_err(|e| e.to_string())
        } else {
            Err("это не файл карты".into())
        };
        match text.and_then(|t| MapData::parse(&t, &stem)) {
            Ok(m) if maps.iter().any(|o| o.name == m.name) => {
                errors.push(format!("{}: карта «{}» уже есть", path.display(), m.name))
            }
            Ok(m) => maps.push(m),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    (maps, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(f: impl Fn(usize, usize) -> char) -> String {
        (0..14).map(|y| (0..20).map(|x| f(x, y)).collect::<String>() + "\n").collect()
    }

    #[test]
    fn parses_name_tiles_and_bases() {
        let text = format!(
            "; комментарий\nname: Тест\nvision: own\n{}",
            field(|x, y| match (x, y) {
                (1, 1) => 'R',
                (18, 12) => 'B',
                (5, _) => '#',
                _ => '.',
            })
        );
        let m = MapData::parse(&text, "файл").unwrap();
        assert_eq!((m.name.as_str(), m.w, m.h), ("Тест", 20, 14));
        assert_eq!(m.bases, Some([(1, 1), (18, 12)]));
        assert_eq!(m.tiles[5], Tile::Brick);
    }

    #[test]
    fn bad_maps_are_rejected() {
        let wall = |x, y| match (x, y) {
            (1, 1) => 'R',
            (18, 12) => 'B',
            (9, _) => '@',
            _ => '.',
        };
        assert!(MapData::parse(&field(wall), "x").unwrap_err().contains("доехать"));
        assert!(MapData::parse("....\n....", "x").unwrap_err().contains("размер"));
        assert!(MapData::parse(&field(|_, _| '?'), "x").unwrap_err().contains("знак"));
        assert!(MapData::parse(&field(|_, _| '~'), "x").is_err());
        assert!(MapData::parse(&field(|x, _| if x == 0 { 'R' } else { '.' }), "x").is_err());

        let good = MapData::parse(&field(|_, _| '.'), "x").unwrap();
        assert!(MapData { w: 1000, ..good.clone() }.validate().is_err());
        assert!(MapData { w: 21, ..good.clone() }.validate().is_err());
        assert!(MapData { name: "\x1b[2J".into(), ..good.clone() }.validate().is_err());
        assert!(MapData { bases: Some([(500, 0), (0, 0)]), ..good }.validate().is_err());
    }

    #[test]
    fn bundled_maps_are_valid() {
        let (maps, errors) = load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../maps"));
        assert_eq!(errors, Vec::<String>::new());
        assert!(maps.len() >= 4);
    }

    #[test]
    fn control_points_are_parsed_and_checked() {
        let map = |marks: &'static [(char, usize, usize)]| {
            let text = (0..20).flat_map(|y| {
                let sign = move |x| marks.iter().find(|m| (m.1, m.2) == (x, y)).map_or('.', |m| m.0);
                (0..40).map(sign).chain(['\n'])
            });
            MapData::parse(&text.collect::<String>(), "x")
        };
        let good = [('1', 6, 5), ('2', 19, 9), ('2', 20, 9), ('2', 19, 10), ('2', 20, 10), ('3', 33, 14)];
        let m = map(Box::leak(Box::new(good))).unwrap();
        assert_eq!(m.points, [(12, 10), (39, 19), (66, 28)], "блок 2×2 — это его середина");
        assert_eq!(m.points_or_auto(), m.points);
        let err = |marks| map(marks).unwrap_err();
        assert!(err(&[('1', 6, 5), ('2', 20, 9)]).contains("три или пять"));
        assert!(err(&[('1', 6, 5), ('3', 20, 9)]).contains("точки 2 нет"));
        assert!(err(&[('1', 6, 5), ('1', 20, 9)]).contains("разных местах"));
        assert!(err(&[('1', 6, 5), ('2', 9, 5), ('3', 33, 14)]).contains("близко к другой"));
        assert!(
            err(&[('R', 6, 2), ('B', 33, 17), ('1', 6, 5), ('2', 20, 9), ('3', 30, 5)]).contains("к базе")
        );
        let bad = |points| MapData { points, ..m.clone() }.validate().is_err();
        assert!(bad(vec![(u16::MAX, 10), (39, 19), (66, 28)]), "за краем карты");
        assert!(bad(vec![(0, 0), (39, 19), (66, 28)]), "в углу круг почти весь за картой");
        assert!(bad(vec![(12, 10); 3000]));
    }

    /// Точки стоят симметрично и там, куда можно доехать, — и авторские, и
    /// подобранные сервером.
    #[test]
    fn control_points_are_symmetric_on_bundled_maps() {
        let (maps, _) = load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../maps"));
        assert!(maps.iter().filter(|m| !m.points.is_empty()).count() >= 4);
        for m in maps {
            let auto = MapData { points: vec![], ..m.clone() }.points_or_auto();
            for points in [m.points_or_auto(), auto] {
                let (mx, my) = (2 * (m.w - 1), 2 * (m.h - 1));
                let has =
                    |f: &dyn Fn(u16, u16) -> (u16, u16)| points.iter().all(|p| points.contains(&f(p.0, p.1)));
                // Свою карту игрок вправе сделать и несимметричной.
                let (w, h) = (m.w as i32, m.h as i32);
                let like = |f: &dyn Fn(i32, i32) -> (i32, i32)| {
                    (0..w * h).all(|k| m.tile(k % w, k / w) == m.tile(f(k % w, k / w).0, f(k % w, k / w).1))
                };
                let even = like(&|x, y| (w - 1 - x, h - 1 - y)) || like(&|x, y| (w - 1 - x, y));
                let fair = has(&|x, y| (mx - x, my - y)) || has(&|x, y| (mx - x, y));
                assert!(fair || !even, "{}: {points:?}", m.name);
                assert!(points.len() >= 3);
                assert_eq!(MapData { points, ..m.clone() }.validate(), Ok(()), "{}", m.name);
            }
        }
    }

    #[test]
    fn points_are_found_on_any_valid_map() {
        for (w, h) in [(16, 12), (120, 12), (16, 90), (120, 90)] {
            let tiles = vec![Tile::Floor; w as usize * h as usize];
            let m = MapData { name: "x".into(), w, h, tiles, ..Default::default() };
            let points = m.points_or_auto();
            assert!(points.len() % 2 == 1 && points.iter().all(|p| p.0 < 2 * w && p.1 < 2 * h));
        }
        // Проходим только узкий извилистый коридор.
        let maze = field(|x, y| if y % 2 == 0 || x == if y % 4 == 1 { 0 } else { 19 } { '.' } else { '@' });
        assert!(!MapData::parse(&maze, "x").unwrap().points_or_auto().is_empty());
    }

    #[test]
    fn heights_zones_and_special_tiles_are_parsed() {
        let sign = |x, y| match (x, y) {
            (1, 1) => 'r',
            (18, 12) => 'b',
            (9, 6) => 's',
            (5, 5) => '/',
            (3, 3) | (16, 10) => 'x',
            (4, 9) => 'o',
            (5, 9) => '+',
            (6, 9) => '=',
            (7, 9) => ',',
            _ => '.',
        };
        let flat = field(sign);
        let relief: String = field(|x, _| if x > 5 { '^' } else { '.' });
        let m = MapData::parse(&format!("{flat}high:\n{relief}"), "x").unwrap();
        assert_eq!(m.spawns, [vec![(1, 1)], vec![(18, 12)], vec![(9, 6)]]);
        assert!(m.high(6, 0) && !m.high(5, 0));
        assert_eq!(m.portal_exit(3 * 20 + 3), Some(10 * 20 + 16));
        let kinds: Vec<Tile> = (4..8).map(|x| m.tile(x, 9)).collect();
        assert_eq!(kinds, [Tile::Barrel, Tile::Repair, Tile::Road, Tile::Mud]);
        assert!(MapData::parse(&flat, "x").unwrap().high.is_empty());

        let err = |f: &dyn Fn(usize, usize) -> char, relief: &str| {
            MapData::parse(&format!("{}{relief}", field(f)), "x").unwrap_err()
        };
        assert!(err(&|x, y| if (x, y) == (3, 3) { 'x' } else { '.' }, "").contains("ровно два"));
        assert!(err(&|x, y| if (x, y) == (3, 3) { 'r' } else { '.' }, "").contains("обеим"));
        assert!(err(&|_, _| 's', "").contains("больше 200"));
        assert!(err(&|_, _| '.', "high:\n?").contains("непонятный"));
        // Без пандуса базы на разных высотах не связаны.
        let bases = |x, y| match (x, y) {
            (1, 1) => 'R',
            (18, 12) => 'B',
            _ => '.',
        };
        assert!(err(&bases, &format!("high:\n{relief}")).contains("доехать"));
        assert!(MapData { high: vec![true; 3], ..m.clone() }.validate().is_err());
        assert!(MapData { spawns: [vec![(500, 1)], vec![(1, 1)], vec![]], ..m }.validate().is_err());
    }
}
