//! Отрисовка поля боя полублоками: один символ терминала — два «пикселя».
//!
//! Масштабов два: «ближе» — клетка 5×5 пикселей, как в мире игры, «дальше» —
//! 3×3. Функции рисования работают в экранных пикселях выбранного масштаба.
//!
//! В дальнем масштабе целый пиксель — слишком грубый шаг: картинка дёргалась бы
//! 11 раз в секунду. Поэтому там сдвиг считается четвертями пикселя, а цвета
//! соседних пикселей смешиваются по площади (`Canvas::shifted`, `soft`).

use crate::app::Match;
use crate::fog::under_span;
use crate::{points, preview};
use protocol::motion::Ground;
use protocol::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use std::time::{Duration, Instant};

pub use view::{hash, Rgb};

pub const RED: Rgb = [240, 80, 80];
pub const BLUE: Rgb = [80, 150, 255];
const MINE: Rgb = [90, 220, 110];
/// Сторона клетки на экране в дальнем масштабе.
pub const FAR: i32 = 3;
/// На сколько долей делится пиксель при плавном сдвиге.
const FINE_STEPS: i32 = 4;
pub const VOID: Rgb = [8, 8, 14];
/// Темнее — не видно теней и следов, светлее — с полом сливаются танки.
const FLOOR: Rgb = [37, 38, 47];
const FOES: [Rgb; 8] = [
    [240, 90, 80],
    [255, 160, 60],
    [190, 110, 250],
    [70, 190, 240],
    [250, 110, 180],
    [220, 210, 80],
    [90, 130, 250],
    [60, 200, 180],
];

pub fn color(c: Rgb) -> Color {
    Color::Rgb(c[0], c[1], c[2])
}

pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8)
}

fn shade(c: Rgb, k: f32) -> Rgb {
    c.map(|v| (v as f32 * k).min(255.0) as u8)
}

/// Цвет участника; в командных режимах — цвет команды.
pub fn player_color(id: u32, team: Team, me: u32) -> Rgb {
    match team {
        Team::Red => RED,
        Team::Blue => BLUE,
        Team::Solo if id == me => MINE,
        Team::Solo => FOES[id as usize % FOES.len()],
    }
}

#[derive(Clone)]
pub(crate) struct Canvas {
    w: i32,
    h: i32,
    /// Сторона клетки (и танка) в пикселях экрана.
    pub(crate) ts: i32,
    /// Координаты левого верхнего пикселя.
    ox: i32,
    oy: i32,
    px: Vec<Rgb>,
}

impl Canvas {
    /// Мировая координата в экранном масштабе.
    fn sc(&self, v: i16) -> i32 {
        (v as i32 * self.ts).div_euclid(TILE)
    }
    fn at(&mut self, x: i32, y: i32) -> Option<&mut Rgb> {
        let (x, y) = (x - self.ox, y - self.oy);
        ((0..self.w).contains(&x) && (0..self.h).contains(&y))
            .then(|| &mut self.px[(y * self.w + x) as usize])
    }
    fn set(&mut self, x: i32, y: i32, c: Rgb) {
        if let Some(p) = self.at(x, y) {
            *p = c;
        }
    }
    pub(crate) fn blend(&mut self, x: i32, y: i32, c: Rgb, t: f32) {
        if let Some(p) = self.at(x, y) {
            *p = mix(*p, c, t);
        }
    }

    /// Отсвет: пиксели вокруг светлеют и берут оттенок огня.
    fn glow(&mut self, (cx, cy): (i32, i32), radius: f32, col: Rgb, power: f32) {
        let n = radius.ceil() as i32;
        for dy in -n..=n {
            for dx in -n..=n {
                let far = ((dx * dx + dy * dy) as f32).sqrt() / radius;
                if let Some(p) = self.at(cx + dx, cy + dy).filter(|_| far < 1.0) {
                    let k = power * (1.0 - far) * (1.0 - far);
                    *p = std::array::from_fn(|i| (p[i] as f32 * (1.0 + k) + col[i] as f32 * 0.4 * k) as u8);
                }
            }
        }
    }

    /// Холст на пиксель меньше, сдвинутый на долю пикселя `f` (в 1/FINE_STEPS).
    fn shifted(&self, f: (i32, i32)) -> Canvas {
        let (w, h) = (self.w - 1, self.h - 1);
        let mut out = Vec::with_capacity((w * h) as usize);
        let k = weights(f);
        for y in 0..h {
            for x in 0..w {
                let i = (y * self.w + x) as usize;
                let row = self.w as usize;
                out.push(weigh([self.px[i], self.px[i + 1], self.px[i + row], self.px[i + row + 1]], k));
            }
        }
        Canvas { w, h, px: out, ..*self }
    }
}

/// Оставляет от сдвига короткий переход: четверти притягиваются к целому
/// пикселю, смешивается только половина. Три четверти пути картинка чёткая.
fn settle(q: i32) -> i32 {
    match q.rem_euclid(FINE_STEPS) {
        1 => q - 1,
        3 => q + 1,
        _ => q,
    }
}

/// Ближайший целый пиксель — для всего, что стоит на месте.
fn to_whole(q: i32) -> i32 {
    (q + FINE_STEPS / 2).div_euclid(FINE_STEPS) * FINE_STEPS
}

/// Огрубляет цвет до шага 4. На глаз это не видно, зато почти одинаковые клетки
/// становятся равными, и терминалу уходит заметно меньше данных.
fn coarse(c: Rgb) -> Rgb {
    c.map(|v| v.saturating_add(2) & !3)
}

/// Доли площади четырёх соседних пикселей: текущий, правый, нижний, угловой.
fn weights((fx, fy): (i32, i32)) -> [i32; 4] {
    let (gx, gy) = (FINE_STEPS - fx, FINE_STEPS - fy);
    [gx * gy, fx * gy, gx * fy, fx * fy]
}

fn weigh(px: [Rgb; 4], k: [i32; 4]) -> Rgb {
    let total = FINE_STEPS * FINE_STEPS;
    std::array::from_fn(|c| {
        let sum: i32 = px.iter().zip(k).map(|(p, k)| p[c] as i32 * k).sum();
        ((sum + total / 2) / total) as u8
    })
}

/// Перевод мировых координат в экранные доли пикселя.
#[derive(Clone, Copy)]
struct Scale {
    ts: i32,
    /// Плавный сдвиг включён; иначе всё округляется до целых пикселей.
    smooth: bool,
}

impl Scale {
    /// Левый верхний угол предмета.
    fn corner(self, v: f32) -> i32 {
        let px = v * self.ts as f32 / TILE as f32 + 0.001;
        if self.smooth {
            (px * FINE_STEPS as f32).round() as i32
        } else {
            px.floor() as i32 * FINE_STEPS
        }
    }
    /// Центр мирового пикселя.
    fn center(self, v: f32) -> i32 {
        if self.smooth {
            let px = (v + 0.5) * self.ts as f32 / TILE as f32 - 0.5;
            (px * FINE_STEPS as f32).round() as i32
        } else {
            self.corner(v)
        }
    }
}

fn tile_pixel(t: Tile, x: i32, y: i32, tick: u32, ts: i32) -> Rgb {
    let (lx, ly) = (x % ts, y % ts);
    let far = ts == FAR;
    let n = hash(x, y);
    match t {
        Tile::Floor => {
            let base = if (x / ts + y / ts) % 2 == 0 { FLOOR } else { [42, 43, 53] };
            if n % 23 == 0 {
                [55, 56, 67]
            } else {
                base
            }
        }
        Tile::Brick | Tile::CrackedBrick => {
            let mortar = if far {
                (lx, ly) == (1, 2) || (lx, ly) == (2, 0)
            } else {
                ly == 2 || (if ly < 2 { lx == 2 } else { lx == 4 })
            };
            if t == Tile::CrackedBrick && n % 5 < 2 {
                [40, 32, 32]
            } else if mortar {
                [112, 46, 36]
            } else {
                shade([196, 98, 56], 0.9 + (n % 5) as f32 * 0.05)
            }
        }
        Tile::Steel | Tile::Heavy => match (lx, ly) {
            (0, _) | (_, 0) => [200, 208, 220],
            (a, b) if a == ts - 1 || b == ts - 1 => [88, 96, 110],
            (2, 2) => [220, 228, 240],
            _ => [146, 154, 170],
        },
        Tile::Water => {
            let wave = (x + 2 * y + (tick / 10) as i32) % 9;
            match wave {
                0 => [120, 190, 240],
                1 | 2 => [50, 120, 210],
                _ => [34, 88, 176],
            }
        }
        // Издали листва чуть ровнее, чтобы не рябила на ходу.
        Tile::Bush if far => match n % 6 {
            0 => [40, 98, 44],
            1 | 2 => [62, 142, 60],
            3 => [82, 164, 70],
            _ => [48, 118, 50],
        },
        Tile::Road => match (lx, ly) {
            _ if n % 19 == 0 => [84, 81, 77],
            (0, 0) => [102, 96, 83],
            _ => [70, 67, 66],
        },
        Tile::Mud => match n % 7 {
            0 | 1 => [66, 48, 30],
            2 => [92, 70, 44],
            _ => [78, 57, 35],
        },
        // Ступени от тёмного к светлому.
        Tile::Ramp => {
            if (lx + ly) % 2 == 0 {
                [128, 118, 96]
            } else {
                [84, 78, 74]
            }
        }
        Tile::Barrel => {
            let mid = ts / 2;
            match (lx - mid).abs().max((ly - mid).abs()) {
                0 => [255, 224, 90],
                r if r == mid && (lx - mid).abs() == (ly - mid).abs() => FLOOR,
                _ if ly == mid => [120, 30, 26],
                _ => [214, 58, 40],
            }
        }
        Tile::Repair => {
            let mid = ts / 2;
            let cross = lx == mid || ly == mid;
            let glow = (tick / 12) % 2 == 0;
            match cross {
                true if glow => [120, 250, 150],
                true => [80, 210, 115],
                false => [28, 58, 44],
            }
        }
        Tile::PortalA | Tile::PortalB | Tile::PortalC => {
            let col = match t {
                Tile::PortalA => [225, 90, 245],
                Tile::PortalB => [80, 220, 235],
                _ => [250, 190, 70],
            };
            let mid = ts / 2;
            let r = (lx - mid).abs().max((ly - mid).abs());
            shade(col, if (r + (tick / 8) as i32) % 2 == 0 { 1.0 } else { 0.45 })
        }
        // Настил моста: доски поперёк и светлые балки.
        Tile::Bridge => match (lx + ly) % 3 {
            _ if n % 13 == 0 => [112, 80, 50],
            0 => [104, 74, 46],
            _ => [150, 110, 68],
        },
        // Сверху туннель — та же высота, вдоль хода светлые метки.
        Tile::Tunnel => {
            let mid = ts / 2;
            if (lx, ly) == (mid, mid) {
                [196, 180, 120]
            } else {
                [80, 75, 100]
            }
        }
        Tile::Bush => match n % 6 {
            0 => [36, 88, 40],
            1 | 2 => [66, 150, 62],
            3 => [96, 184, 76],
            _ => [48, 118, 50],
        },
    }
}

/// Высота светлее низины, у обрыва светлая кромка, а под ним — тень.
fn relief(map: &MapData, t: Tile, (x, y): (i32, i32), ts: i32, c: Rgb) -> Rgb {
    if t == Tile::Ramp {
        return c;
    }
    let (tx, ty) = (x / ts, y / ts);
    let drop = |dx: i32, dy: i32| map.cliff((tx, ty), (tx + dx, ty + dy));
    if !map.high(tx, ty) && !t.is_span() {
        // Свет сверху: тень ложится на клетку под обрывом.
        return if y % ts == 0 && drop(0, -1) { shade(c, 0.45) } else { c };
    }
    let rim = (x % ts == 0 && tx > 0 && drop(-1, 0))
        || (x % ts == ts - 1 && tx + 1 < map.w as i32 && drop(1, 0))
        || (y % ts == 0 && ty > 0 && drop(0, -1))
        || (y % ts == ts - 1 && ty + 1 < map.h as i32 && drop(0, 1));
    match t {
        // Въезд в туннель — чёрный проём.
        Tile::Tunnel if rim => [8, 8, 12],
        Tile::Bridge if rim => [214, 176, 118],
        Tile::Bridge | Tile::Tunnel => c,
        _ if rim => [150, 142, 176],
        Tile::Floor => mix(c, [122, 114, 150], 0.6),
        _ => mix(c, [255; 3], 0.1),
    }
}

/// Тень от стены на соседней клетке. Свет падает слева сверху.
fn wall_shadow(map: &MapData, t: Tile, (x, y): (i32, i32), ts: i32) -> f32 {
    let (tx, ty) = (x / ts, y / ts);
    let casts = |x: i32, y: i32| {
        x >= 0 && y >= 0 && map.tile(x, y).blocks_sight() && map.high(x, y) == map.high(tx, ty)
    };
    if t.blocks_bullet() || t.is_span() {
        1.0
    } else if y % ts == 0 && casts(tx, ty - 1) {
        0.55
    } else if x % ts == 0 && casts(tx - 1, ty) {
        0.7
    } else {
        1.0
    }
}

/// Готовые пиксели земли и стен: они почти не меняются, а считать их в каждом
/// кадре — самая долгая часть отрисовки.
#[derive(Default)]
pub struct Floor {
    ts: i32,
    px: Vec<Option<Rgb>>,
}

impl Floor {
    /// Карта изменилась: посчитать заново.
    pub fn stale(&mut self) {
        self.px.clear();
    }

    fn pixel(&mut self, map: &MapData, (x, y): (i32, i32), ts: i32, tick: u32) -> Rgb {
        let w = map.w as i32 * ts;
        if self.ts != ts || self.px.is_empty() {
            self.ts = ts;
            self.px.clear();
            self.px.resize((w * map.h as i32 * ts) as usize, None);
        }
        let kept = &mut self.px[(y * w + x) as usize];
        if let Some(c) = *kept {
            return c;
        }
        let t = map.tiles[(y / ts * map.w as i32 + x / ts) as usize];
        let c = relief(map, t, (x, y), ts, tile_pixel(t, x, y, tick, ts));
        let c = shade(c, wall_shadow(map, t, (x, y), ts));
        let moving = matches!(t, Tile::Water | Tile::Repair) || t.is_portal();
        if !moving {
            *kept = Some(c);
        }
        c
    }
}

/// Рисунок для экрана помощи — тот же, что в бою.
pub enum Icon {
    Tank(Class),
    Pickup(PickupKind),
    Tile(Tile),
    /// Край высоты с пандусом.
    High,
    Flag,
}

/// Иконка в `ts`+1 знаков шириной и (`ts`+1)/2 строк высотой.
pub fn icon(what: Icon, ts: i32, tick: u32) -> Vec<Line<'static>> {
    let mut c = Canvas {
        w: ts + 1,
        h: ts + 1,
        ts,
        ox: 0,
        oy: 0,
        px: vec![[22, 23, 34]; ((ts + 1) * (ts + 1)) as usize],
    };
    let mid = (TILE / 2) as i16;
    match what {
        Icon::Tank(class) => {
            let t = TankView {
                id: 1,
                x: 0,
                y: 0,
                dir: Dir::Up,
                up: false,
                team: Team::Solo,
                class,
                pivot: None,
                ghost: false,
                hp: 0,
                shield: false,
                idle: IDLE,
                protected: false,
            };
            // Ниже на пиксель: у снайпера ствол длиннее танка.
            draw_tank(&mut c, &t, (0, 1), 0, 1, 0);
        }
        Icon::Pickup(kind) => draw_pickup(&mut c, &PickupView { x: mid, y: mid, kind }, tick),
        Icon::Tile(t) => (0..ts * ts).for_each(|i| {
            let (x, y) = (i % ts, i / ts);
            c.set(x, y, tile_pixel(t, x, y, tick, ts));
        }),
        Icon::High => {
            let tiles = vec![Tile::Floor; 9];
            let high = vec![false, false, false, false, true, true, false, true, true];
            let map = MapData { w: 3, h: 3, tiles, high, ..Default::default() };
            (0..ts * ts).for_each(|i| {
                // Левый верхний угол высоты: видны обе кромки.
                let (x, y) = (i % ts, i / ts);
                let at = (x + ts - 1, y + ts - 1);
                c.set(x, y, relief(&map, Tile::Floor, at, ts, tile_pixel(Tile::Floor, at.0, at.1, tick, ts)));
            });
        }
        Icon::Flag => {
            let f = FlagView { team: Team::Red, x: 0, y: 0, home: true, carrier: None };
            draw_flag(&mut c, &f, (1, ts - 2), tick);
        }
    }
    let row = |y: i32| {
        let cell = |x: i32| {
            let at = |y: i32| color(c.px[(y * c.w + x) as usize]);
            Span::styled("▀", Style::new().fg(at(2 * y)).bg(at(2 * y + 1)))
        };
        Line::from((0..c.w).map(cell).collect::<Vec<_>>())
    };
    (0..c.h / 2).map(row).collect()
}

/// Спрайты «вверх»: 1 — гусеница, 2 — корпус, 3 — башня и ствол.
/// Штурмовик двуствольный, у снайпера узкий нос и длинный ствол.
const SPRITES: [[[u8; 5]; 5]; 3] = [
    [[1, 3, 0, 3, 1], [1, 3, 2, 3, 1], [1, 3, 3, 3, 1], [1, 2, 3, 2, 1], [1, 2, 2, 2, 1]],
    [[1, 0, 3, 0, 1], [1, 2, 3, 2, 1], [1, 3, 3, 3, 1], [1, 3, 3, 3, 1], [1, 2, 2, 2, 1]],
    [[0, 0, 3, 0, 0], [1, 0, 3, 0, 1], [1, 2, 3, 2, 1], [1, 3, 3, 3, 1], [1, 2, 2, 2, 1]],
];

/// То же для дальнего масштаба.
const FAR_SPRITES: [[[u8; 3]; 3]; 3] =
    [[[3, 1, 3], [2, 3, 2], [2, 2, 2]], [[1, 3, 1], [2, 3, 2], [2, 2, 2]], [[0, 3, 0], [2, 3, 2], [1, 2, 1]]];

pub fn sprite(class: Class, dir: Dir, x: i32, y: i32, ts: i32) -> u8 {
    let n = ts - 1;
    let (sx, sy) = match dir {
        Dir::Up => (x, y),
        Dir::Down => (n - x, n - y),
        Dir::Left => (y, x),
        Dir::Right => (y, n - x),
    };
    if ts == FAR {
        FAR_SPRITES[crate::gfx::look(class)][sy as usize][sx as usize]
    } else {
        SPRITES[crate::gfx::look(class)][sy as usize][sx as usize]
    }
}

/// `track` — путь вдоль хода: по нему бегут траки гусениц.
fn draw_tank(c: &mut Canvas, t: &TankView, (x0, y0): (i32, i32), track: i32, me: u32, tick: u32) {
    let ts = c.ts;
    let mut body = player_color(t.id, t.team, me);
    if t.protected && tick / 4 % 2 == 0 {
        body = mix(body, [255; 3], 0.55);
    }
    let turret = if t.id == me { [255, 236, 130] } else { mix(body, [255; 3], 0.45) };
    let solid = if t.ghost { 0.4 } else { 1.0 };
    for y in 0..ts {
        for x in 0..ts {
            let col = match sprite(t.class, t.dir, x, y, ts) {
                1 => {
                    let along = track + if matches!(t.dir, Dir::Up | Dir::Down) { y } else { x };
                    shade(body, if along % 2 == 0 { 0.35 } else { 0.55 })
                }
                2 => shade(body, if ts == FAR { 1.0 } else { 0.85 }),
                3 => turret,
                _ => continue,
            };
            c.blend(x0 + x, y0 + y, col, solid);
        }
    }
    if t.class == Class::Sniper {
        let (dx, dy) = t.dir.delta();
        let (mid, tip) = (ts / 2, ts / 2 + 1);
        c.blend(x0 + mid + dx * tip, y0 + mid + dy * tip, turret, solid);
    }
    if t.shield {
        for k in -1..=ts {
            for (x, y) in [(k, -1), (k, ts), (-1, k), (ts, k)] {
                c.blend(x0 + x, y0 + y, [90, 230, 255], 0.6);
            }
        }
    }
    // Полоска здоровья.
    let max = t.class.stats().hp as i32;
    let full = match t.hp as i32 * 3 / max {
        0 | 1 => [230, 60, 60],
        2 => [250, 200, 60],
        _ => [90, 220, 100],
    };
    let bar = max.min(ts);
    for k in 0..bar {
        let col = if k * max < t.hp as i32 * bar { full } else { [60, 40, 44] };
        c.set(x0 + (ts - bar) / 2 + k, y0 - 2, col);
    }
}

pub fn call_color(call: TeamCall) -> Rgb {
    match call {
        TeamCall::Attack => [255, 130, 60],
        TeamCall::Help => [255, 90, 160],
        TeamCall::Defend => [90, 230, 255],
    }
}

pub fn pickup_color(kind: PickupKind) -> Rgb {
    match kind {
        PickupKind::Repair => [90, 240, 120],
        PickupKind::Shield => [90, 230, 255],
        PickupKind::Rapid => [255, 140, 60],
        PickupKind::Speed => [255, 230, 80],
        PickupKind::Power => [255, 70, 70],
        PickupKind::Pierce => [215, 222, 240],
        PickupKind::Ghost => [180, 120, 255],
        PickupKind::Radar => [255, 120, 200],
        PickupKind::Supplies => [225, 135, 75],
    }
}

/// Значок 3×3, строка — три бита.
pub fn pickup_icon(kind: PickupKind) -> [u8; 3] {
    match kind {
        PickupKind::Repair => [0b010, 0b111, 0b010],
        PickupKind::Shield => [0b111, 0b111, 0b010],
        PickupKind::Rapid => [0b101, 0b101, 0b101],
        PickupKind::Speed => [0b110, 0b011, 0b110],
        PickupKind::Power => [0b101, 0b010, 0b101],
        PickupKind::Pierce => [0b010, 0b111, 0b111],
        PickupKind::Ghost => [0b111, 0b111, 0b101],
        PickupKind::Radar => [0b111, 0b101, 0b111],
        PickupKind::Supplies => [0b110, 0b111, 0b011],
    }
}

fn draw_pickup(c: &mut Canvas, p: &PickupView, tick: u32) {
    let col = pickup_color(p.kind);
    let icon = pickup_icon(p.kind);
    let glow = 0.25 + 0.15 * (tick as f32 / 6.0).sin();
    let (cx, cy, n) = (c.sc(p.x), c.sc(p.y), c.ts / 2);
    for dy in -n..=n {
        for dx in -n..=n {
            let (x, y) = (cx + dx, cy + dy);
            if dx.abs() < 2 && dy.abs() < 2 && icon[(dy + 1) as usize] >> (1 - dx) & 1 == 1 {
                c.set(x, y, col);
            } else {
                c.blend(x, y, col, glow);
            }
        }
    }
}

fn draw_flag(c: &mut Canvas, f: &FlagView, (x, y): (i32, i32), tick: u32) {
    let y = if f.carrier.is_some() { y - c.ts } else { y };
    let col = if f.team == Team::Red { RED } else { BLUE };
    for dy in -3..=2 {
        c.set(x - 1, y + dy, [240, 240, 240]);
    }
    for dy in 0..3 {
        for dx in 0..4 {
            let wave = ((tick / 6) as i32 + dx) / 2 % 2;
            c.set(x + dx, y - 3 + dy + if dx > 1 { wave } else { 0 }, col);
        }
    }
}

/// `smooth` — сдвиг долями пикселя: только для дальнего масштаба и TrueColor.
#[allow(dead_code)] // самый мелкий масштаб отключён, вызов закомментирован в `ui::game`
pub fn draw(buf: &mut Buffer, area: Rect, m: &Match, me: u32, smooth: bool) {
    let (Some(map), Some(s)) = (&m.map, &m.snap) else { return };
    let (w, h) = (area.width as i32, area.height as i32 * 2);
    let ts = FAR;
    let scale = Scale { ts, smooth };
    let (mw, mh) = (map.w as i32 * ts, map.h as i32 * ts);
    // Камера следует за танком, но не выходит за карту. Считается она от того же
    // угла, что и танк, поэтому он стоит на экране ровно и всегда чёткий.
    let origin = |axis: usize, cam: f32, view: i32, size: i32| {
        if size <= view {
            (size - view) / 2 * FINE_STEPS
        } else {
            let q = scale.corner(cam);
            let q = if m.camera_rests(axis) { to_whole(q) } else { settle(q) };
            let at = q + (ts / 2 - view / 2) * FINE_STEPS;
            at.clamp(-2 * FINE_STEPS, (size + 2 - view) * FINE_STEPS)
        }
    };
    let (qx, qy) = (origin(0, m.cam.0, w, mw), origin(1, m.cam.1, h, mh));
    let (ox, oy) = (qx.div_euclid(FINE_STEPS), qy.div_euclid(FINE_STEPS));
    let part = (qx.rem_euclid(FINE_STEPS), qy.rem_euclid(FINE_STEPS));
    let tile = |x: i32, y: i32| {
        ((0..mw).contains(&x) && (0..mh).contains(&y))
            .then(|| map.tiles[(y / ts * map.w as i32 + x / ts) as usize])
    };

    let mut ground = m.ground.lock().unwrap();
    // Неподвижный мир рисуем в целых пикселях с запасом и сдвигаем целиком.
    let mut c = Canvas { w: w + 1, h: h + 1, ts, ox, oy, px: vec![VOID; ((w + 1) * (h + 1)) as usize] };
    for y in oy..=oy + h {
        for x in ox..=ox + w {
            match tile(x, y) {
                Some(_) => c.set(x, y, ground.pixel(map, (x, y), ts, s.tick)),
                None if (-1..=mw).contains(&x) && (-1..=mh).contains(&y) => c.set(x, y, [90, 96, 120]),
                None => {}
            }
        }
    }
    for ((wx, wy), dark) in m.trail.iter(Instant::now()) {
        // Издали пикселей меньше, чем в мире: берём те, что попали в середину.
        let (x, y) = ((wx * ts).div_euclid(TILE), (wy * ts).div_euclid(TILE));
        let shown = |p: i32, world: i32| (2 * p + 1) * TILE / (2 * ts) == world;
        let soft = matches!(tile(x, y), Some(Tile::Floor | Tile::Road | Tile::Mud | Tile::Ramp));
        if soft && shown(x, wx) && shown(y, wy) {
            c.blend(x, y, VOID, dark);
        }
    }
    for (base, col) in m.bases.iter().zip([RED, BLUE]) {
        if let Some((bx, by)) = base {
            let (bx, by) = (c.sc(*bx), c.sc(*by));
            for dy in -ts..=ts {
                for dx in -ts..=ts {
                    let edge = dx.abs().max(dy.abs()) == ts;
                    c.blend(bx + dx, by + dy, col, if edge { 0.6 } else { 0.18 });
                }
            }
        }
    }
    points::draw(&mut c, &s.points, s.tick);
    // Стройка: клетка заполняется кирпичом снизу вверх.
    if let Some(((tx, ty), done)) = s.you.site {
        for y in 0..ts {
            for x in 0..ts {
                let ready = (ts - y) * 100 <= done as i32 * ts + 50;
                let (px, py) = (tx as i32 * ts + x, ty as i32 * ts + y);
                c.blend(px, py, pickup_color(PickupKind::Supplies), if ready { 0.8 } else { 0.25 });
            }
        }
    }
    for p in &s.pickups {
        draw_pickup(&mut c, p, s.tick);
    }
    if let Some(z) = s.zone {
        let (x0, y0, x1, y1) = (c.sc(z.x0), c.sc(z.y0), c.sc(z.x1), c.sc(z.y1));
        for y in oy..=oy + h {
            for x in ox..=ox + w {
                if tile(x, y).is_some() && (x < x0 || x > x1 || y < y0 || y > y1) {
                    let stripe = (x + y + (s.tick / 4) as i32) % 8 < 2;
                    c.blend(x, y, [220, 30, 70], if stripe { 0.55 } else { 0.32 });
                }
            }
        }
    }
    let mut c = c.shifted(part);

    // Дальше координаты экранные: (0, 0) — левый верхний угол поля.
    (c.ox, c.oy) = (0, 0);
    let place = |t: &TankView| {
        let p = m.tanks.get(&t.id).copied().unwrap_or((t.x as f32, t.y as f32));
        // Предметы всегда в целых пикселях: на таких мелких размытие режет глаз.
        (to_whole(scale.corner(p.0) - qx), to_whole(scale.corner(p.1) - qy))
    };
    let whole = |(x, y): (i32, i32)| (x.div_euclid(FINE_STEPS), y.div_euclid(FINE_STEPS));
    let point = |x: f32, y: f32| whole((to_whole(scale.center(x) - qx), to_whole(scale.center(y) - qy)));
    // Огонь подсвечивает землю, стены и листву; танки рисуются поверх.
    for b in &s.bullets {
        c.glow(point(b.x as f32, b.y as f32), ts as f32 * 1.6, [255, 190, 90], 0.7);
    }
    for (born, f) in &m.fx {
        let (radius, life, col) = fx_look(f.kind);
        let left = 1.0 - born.elapsed().as_secs_f32() / life;
        if left > 0.0 {
            let radius = 2.5 * radius * ts as f32 / TILE as f32;
            c.glow(point(f.x as f32, f.y as f32), radius, col, 1.5 * left);
        }
    }
    let below = c.px.clone();
    for t in &s.tanks {
        let at = place(t);
        let path = if matches!(t.dir, Dir::Up | Dir::Down) { at.1 + qy } else { at.0 + qx };
        let track = path.div_euclid(FINE_STEPS);
        draw_tank(&mut c, t, whole(at), track, me, s.tick);
        // Листва поверх танка: силуэт немного просвечивает.
        let (x0, y0) = whole(at);
        for y in y0..=y0 + ts {
            for x in x0..=x0 + ts {
                let under = (x * FINE_STEPS + qx + FINE_STEPS / 2, y * FINE_STEPS + qy + FINE_STEPS / 2);
                let (tx, ty) = whole(under);
                let inside = (0..w).contains(&x) && (0..h).contains(&y);
                let Some(over) = tile(tx, ty).filter(|_| inside) else { continue };
                let cover = match over {
                    Tile::Bush => 0.5,
                    // Свой под мостом — силуэтом сквозь настил.
                    _ if under_span(map, (tx.div_euclid(ts), ty.div_euclid(ts)), t.up) => 0.55,
                    _ => 0.0,
                };
                if cover > 0.0 {
                    c.blend(x, y, below[(y * w + x) as usize], cover);
                }
            }
        }
    }
    for b in &s.bullets {
        let (dx, dy) = b.dir.delta();
        let core = if b.heavy { [255, 120, 255] } else { [255, 255, 220] };
        let (x, y) = point(b.x as f32, b.y as f32);
        c.set(x, y, core);
        c.blend(x - dx, y - dy, [255, 190, 70], 0.8);
        c.blend(x - 2 * dx, y - 2 * dy, [255, 120, 40], 0.45);
    }
    for f in &s.flags {
        // Флаг в руках едет вместе с танком, а не по округлённой точке.
        let half = (TANK / 2) as f32;
        let held = f.carrier.and_then(|id| m.tanks.get(&id)).map(|p| (p.0 + half, p.1 + half));
        let (x, y) = held.unwrap_or((f.x as f32, f.y as f32));
        draw_flag(&mut c, f, point(x, y), s.tick);
    }
    for (born, f) in &m.fx {
        let age = born.elapsed();
        draw_fx(&mut c, f, point(f.x as f32, f.y as f32), age);
    }
    let calls: Vec<_> = m
        .calls
        .iter()
        .map(|(id, (born, call, at))| {
            // «Помогите» едет вместе с тем, кто зовёт.
            let half = (TANK / 2) as f32;
            let tank = m.tanks.get(id).filter(|_| *call == TeamCall::Help);
            let (x, y) = tank.map_or(*at, |p| (p.0 + half, p.1 + half));
            (*call, point(x, y), born.elapsed().as_secs_f32())
        })
        .collect();
    // Туман: туда, куда танк не смотрит, сервер врагов не присылает.
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x + ox, y + oy);
            if tile(px, py).is_some() {
                let dark = 1.0 - m.fog.light(px.div_euclid(ts), py.div_euclid(ts));
                if dark > 0.0 {
                    c.blend(x, y, VOID, 0.6 * dark);
                }
            }
        }
    }

    // Метки поверх затемнения: рамка сжимается к месту, как прицел.
    for (call, (x, y), age) in &calls {
        let r = ts + 1 + ((1.0 - age.fract()) * ts as f32) as i32;
        for d in -r..=r {
            // Только уголки: середину не закрываем.
            if d.abs() * 2 > r {
                for (px, py) in [(d, -r), (d, r), (-r, d), (r, d)] {
                    c.blend(x + px, y + py, call_color(*call), 0.9);
                }
            }
        }
    }

    for row in 0..area.height {
        for col in 0..area.width {
            let i = row as usize * 2 * w as usize + col as usize;
            let (mut top, mut bottom) = (c.px[i], c.px[i + w as usize]);
            if scale.smooth {
                (top, bottom) = (coarse(top), coarse(bottom));
            }
            buf[(area.x + col, area.y + row)].set_symbol("▀").set_fg(color(top)).set_bg(color(bottom));
        }
    }

    labels(buf, area, m, me, ts, |t| whole(place(t)), &calls);
}

/// Метка на экране: что, где и сколько секунд.
pub type CallMark = (TeamCall, (i32, i32), f32);

/// Имена, реакции, метки и стрелки к танкам за краем. Координаты — в половинах
/// клетки терминала, `ts` — сторона танка в них же, `place` — его угол.
pub fn labels(
    buf: &mut Buffer,
    area: Rect,
    m: &Match,
    me: u32,
    ts: i32,
    place: impl Fn(&TankView) -> (i32, i32),
    calls: &[CallMark],
) {
    let Some(s) = &m.snap else { return };
    let (w, h) = (area.width as i32, area.height as i32 * 2);
    let mut label = |x: i32, y: i32, text: &str, width: i32, col: Rgb| {
        let (sx, sy) = (x - width / 2, y.div_euclid(2));
        if sx >= 0 && sx + width <= w && sy >= 0 && sy < area.height as i32 {
            let style = Style::new().fg(color(col)).bold();
            buf.set_string(area.x + sx as u16, area.y + sy as u16, text, style);
        }
    };
    // Над полоской здоровья: в крупном масштабе она выше.
    let lift = (ts * 4 / 5).max(4);
    for t in &s.tanks {
        let (x, y) = place(t);
        let x = x + ts / 2;
        if let Some(e) = m.roster.iter().find(|e| e.id == t.id) {
            let col = if t.id == me { [255; 3] } else { mix(player_color(t.id, t.team, me), [255; 3], 0.35) };
            label(x, y - lift, &e.name, e.name.chars().count() as i32, col);
        }
        if let Some((_, r)) = m.reactions.get(&t.id) {
            label(x, y - lift - 2, r.emoji(), 2, [255; 3]);
        }
    }
    for (call, (x, y), _) in calls {
        let (text, col) = (call.title(), call_color(*call));
        let len = text.chars().count() as i32;
        if (0..w).contains(x) && (0..h).contains(y) {
            // Под меткой, а у нижнего края поля — над ней; вбок не выпадает.
            let below = y + 2 * ts + 2;
            let ly = if below < h { below } else { y - 2 * ts - 4 };
            label((*x).clamp(len / 2, (w - len / 2 - 1).max(len / 2)), ly, text, len, col);
        } else {
            // За краем экрана: надпись у края и стрелка в нужную сторону.
            let arrow = match () {
                _ if *x < 0 => "◀",
                _ if *x >= w => "▶",
                _ if *y < 0 => "▲",
                _ => "▼",
            };
            let half = len / 2 + 2;
            let (lx, ly) = ((*x).clamp(half, (w - half - 1).max(half)), (*y).clamp(0, h - 1));
            label(lx, ly, &format!("{arrow} {text}"), len + 2, col);
        }
    }
    // Известные танки за краем экрана (союзники, а с радаром и враги).
    for t in &s.tanks {
        let (x, y) = place(t);
        let (x, y) = (x + ts / 2, y + ts / 2);
        if (0..w).contains(&x) && (0..h).contains(&y) {
            continue;
        }
        let (sx, sy) = (x.clamp(0, w - 1) as u16, (y.clamp(0, h - 1) / 2) as u16);
        buf[(area.x + sx, area.y + sy)].set_symbol("◆").set_fg(color(player_color(t.id, t.team, me)));
    }
}

/// Радиус в пикселях мира, время жизни в секундах и цвет.
pub fn fx_look(kind: FxKind) -> (f32, f32, Rgb) {
    match kind {
        FxKind::Hit => (2.0, 0.18, [255, 220, 120]),
        FxKind::Explosion => (8.0, 0.5, [255, 130, 40]),
        FxKind::Pickup => (6.0, 0.35, [120, 255, 200]),
        FxKind::Blast => (7.0, 0.25, [255, 160, 60]),
        FxKind::Arc(..) | FxKind::Beam(..) => (2.0, 0.2, [90, 230, 255]),
    }
}

fn draw_fx(c: &mut Canvas, f: &Fx, (cx, cy): (i32, i32), age: Duration) {
    let (radius, life, col) = fx_look(f.kind);
    let t = age.as_secs_f32() / life;
    if t >= 1.0 {
        return;
    }
    let r = 1.0 + radius * t * c.ts as f32 / TILE as f32;
    let n = r.ceil() as i32;
    for dy in -n..=n {
        for dx in -n..=n {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            let filled = f.kind != FxKind::Pickup || d > r - 1.5;
            if d <= r && filled {
                let hot = mix([255, 255, 220], col, (d / r + t).min(1.0));
                c.blend(cx + dx, cy + dy, hot, 1.0 - t);
            }
        }
    }
}

/// Мини-карта: препятствия крупными пятнами и точки — только то, что игрок
/// и так знает. Новых сведений о врагах она не даёт.
pub fn minimap(buf: &mut Buffer, area: Rect, m: &Match, me: u32) {
    let (Some(map), Some(s)) = (&m.map, &m.snap) else { return };
    let k = preview::scale(map, area.width, area.height);
    let (pw, ph, mut px) = preview::shrink(map, k);
    px.resize((pw * (ph + ph % 2)) as usize, VOID);
    let mut c = Canvas { w: pw, h: ph + ph % 2, ts: 1, ox: 0, oy: 0, px };
    // Мировая координата -> пиксель мини-карты.
    let at = |v: i16| (v as f32 / (TILE as f32 * k)) as i32;

    for y in 0..ph {
        for x in 0..pw {
            let world = |p: i32| (p as f32 + 0.5) * k * TILE as f32;
            let (wx, wy) = (world(x), world(y));
            c.blend(x, y, [255; 3], 0.18 * m.fog.light(wx as i32 / TILE, wy as i32 / TILE));
            if s.zone
                .is_some_and(|z| wx < z.x0 as f32 || wx > z.x1 as f32 || wy < z.y0 as f32 || wy > z.y1 as f32)
            {
                c.blend(x, y, [220, 30, 70], 0.45);
            }
        }
    }
    points::minimap(&mut c, &s.points, k, s.tick);
    for p in &s.pickups {
        c.set(at(p.x), at(p.y), pickup_color(p.kind));
    }
    for t in s.tanks.iter().filter(|t| t.id != me) {
        c.set(at(t.x + 2), at(t.y + 2), player_color(t.id, t.team, me));
    }
    for f in &s.flags {
        // Флаг мигает белым, чтобы не путать с танком.
        let col = if f.team == Team::Red { RED } else { BLUE };
        c.set(at(f.x), at(f.y), if s.tick / 8 % 2 == 0 { [255; 3] } else { col });
    }
    // Метка мигает крестом: её видно и рядом с точками танков.
    for (id, (born, call, pos)) in &m.calls {
        let half = (TANK / 2) as f32;
        let tank = m.tanks.get(id).filter(|_| *call == TeamCall::Help);
        let (x, y) = tank.map_or(*pos, |p| (p.0 + half, p.1 + half));
        let (x, y) = (at(x as i16), at(y as i16));
        if born.elapsed().as_millis() / 250 % 2 == 0 {
            for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                c.set(x + dx, y + dy, call_color(*call));
            }
        }
    }
    c.set(at(s.you.cam_x), at(s.you.cam_y), if s.tick / 6 % 2 == 0 { [255, 236, 130] } else { MINE });

    let left = area.x + area.width.saturating_sub(pw as u16) / 2;
    for row in 0..(c.h as u16 / 2).min(area.height) {
        for col in 0..(pw as u16).min(area.width) {
            let i = (row as i32 * 2 * pw + col as i32) as usize;
            let (top, bottom) = (c.px[i], c.px[i + pw as usize]);
            buf[(left + col, area.y + row)].set_symbol("▀").set_fg(color(top)).set_bg(color(bottom));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 1.0 / FINE_STEPS as f32;

    fn canvas(w: i32, h: i32) -> Canvas {
        Canvas { w, h, ts: FAR, ox: 0, oy: 0, px: vec![[0; 3]; (w * h) as usize] }
    }

    /// Центр яркости по горизонтали и её сумма.
    fn weight(c: &Canvas) -> (f32, f32) {
        let light = |i: usize| c.px[i][0] as f32;
        let sum: f32 = (0..c.px.len()).map(light).sum();
        let at: f32 = (0..c.px.len()).map(|i| light(i) * (i as i32 % c.w) as f32).sum();
        (at / sum, sum)
    }

    /// Танк едет ровно — картинка сдвигается каждые ~22 мс на одну и ту же
    /// четверть пикселя, а не раз в 88 мс на целый.
    #[test]
    fn far_camera_steps_are_small_and_even() {
        let scale = Scale { ts: FAR, smooth: true };
        let speed = Class::Medium.stats().speed as f32 / 100.0 * TICK_RATE as f32;
        for direction in [1.0, -1.0] {
            let at = |ms: i32| scale.corner(200.0 + direction * speed * ms as f32 / 1000.0);
            let changes: Vec<i32> = (1..3000).filter(|ms| at(*ms) != at(ms - 1)).collect();
            assert!(changes.iter().all(|ms| (at(*ms) - at(ms - 1)).abs() == 1));
            for w in changes.windows(2) {
                assert!((20..=24).contains(&(w[1] - w[0])), "пауза {} мс", w[1] - w[0]);
            }
        }
    }

    /// Картинка чёткая три четверти пути, а сдвиг виден вдвое чаще, чем раз
    /// в пиксель, и никогда не идёт назад.
    #[test]
    fn motion_is_mostly_crisp() {
        let shown: Vec<i32> = (-40..40).map(settle).collect();
        assert!(shown.windows(2).all(|w| (0..=2).contains(&(w[1] - w[0]))));
        let crisp = shown.iter().filter(|q| *q % FINE_STEPS == 0).count();
        assert_eq!(crisp * 4, shown.len() * 3);
        for q in -40..40 {
            assert_eq!(to_whole(q) % FINE_STEPS, 0);
            assert_eq!(settle(-q), -settle(q));
            // Свой танк не дрожит, пока камера едет за ним.
            assert_eq!(to_whole(q - settle(q)), 0);
        }
    }

    #[test]
    fn walls_shade_the_ground_beside_them() {
        let mut tiles = vec![Tile::Floor; 9];
        tiles[4] = Tile::Steel;
        let mut map = MapData { w: 3, h: 3, tiles, ..Default::default() };
        let shadow = |map: &MapData, x, y| wall_shadow(map, map.tile(x / FAR, y / FAR), (x, y), FAR);
        assert!(shadow(&map, 4, 6) < 1.0 && shadow(&map, 6, 4) < 1.0, "снизу и справа");
        for (x, y) in [(4, 2), (2, 4), (4, 4), (4, 7), (0, 0)] {
            assert_eq!(shadow(&map, x, y), 1.0, "{x} {y}");
        }
        // Стена внизу не затеняет высоту.
        map.high = vec![false, false, false, false, false, false, false, true, false];
        assert_eq!(shadow(&map, 4, 6), 1.0);
    }

    #[test]
    fn kept_ground_follows_the_map() {
        let mut tiles = vec![Tile::Floor; 9];
        (tiles[4], tiles[8]) = (Tile::Brick, Tile::Water);
        let mut map = MapData { w: 3, h: 3, tiles, ..Default::default() };
        let all = |g: &mut Floor, map: &MapData, ts: i32, tick| {
            (0..9 * ts * ts).map(|i| g.pixel(map, (i % (3 * ts), i / (3 * ts)), ts, tick)).collect::<Vec<_>>()
        };
        let mut kept = Floor::default();
        for ts in [FAR, TILE, FAR] {
            for tick in [0, 10, 20] {
                assert_eq!(all(&mut kept, &map, ts, tick), all(&mut Floor::default(), &map, ts, tick));
            }
        }
        assert_ne!(all(&mut kept, &map, FAR, 0), all(&mut kept, &map, FAR, 10), "вода движется");
        map.tiles[4] = Tile::Floor;
        kept.stale();
        assert_eq!(all(&mut kept, &map, FAR, 0), all(&mut Floor::default(), &map, FAR, 0));
    }

    #[test]
    fn shifting_moves_light_without_losing_it() {
        let mut c = canvas(9, 5);
        c.set(4, 2, [200; 3]);
        for f in 0..FINE_STEPS {
            let (x, sum) = weight(&c.shifted((f, 0)));
            assert!((x - (4.0 - f as f32 * STEP)).abs() < 0.02 && (sum - 200.0).abs() < 2.0);
        }
    }

    #[test]
    fn grid_aligned_things_stay_crisp() {
        for smooth in [false, true] {
            let scale = Scale { ts: FAR, smooth };
            for tile in 0..40 {
                let v = (tile * TILE) as f32;
                assert_eq!(scale.corner(v), tile * FAR * FINE_STEPS);
                assert_eq!(scale.center(v + 2.0), (tile * FAR + 1) * FINE_STEPS);
            }
        }
        // Без плавного сдвига дробей не бывает.
        let sharp = Scale { ts: FAR, smooth: false };
        assert!((0..500).all(|v| sharp.corner(v as f32 * 0.37) % FINE_STEPS == 0));
    }
}
