//! Средний и крупный масштабы: подробное поле боя обычными символами, в любом терминале.
//!
//! Кадр рисуется в точках, по 2×4 на знак, и ужимается в четвертинки (`▚`, `▘`
//! и другие): два цвета и четыре точки на знак. Панели и подписи — текстом.

use crate::dots;
use crate::fog::{under_span, Fog};
use crate::tiles::{self, mix, mul, rgb, step, v, V};
use crate::world::{
    call_color, color, fx_look, labels, pickup_color, pickup_icon, player_color, sprite, Rgb, BLUE, RED, VOID,
};
use crate::{app::Match, points};
use protocol::motion::Ground;
use protocol::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

/// На столько полос делится кадр: каждую рисует свой поток.
const BANDS: usize = 4;
/// Точек кадра в одном знаке по ширине; по высоте вдвое больше.
const DOTS: i32 = 2;
/// Сторона клетки поля в знаках.
const SIDE: std::ops::RangeInclusive<i32> = 8..=12;
/// Столько клеток должно помещаться на экране, если окно позволяет: иначе врага
/// видно слишком поздно.
const VIEW: (i32, i32) = (20, 11);
/// Запас в клетках позади танка и перед краем обзора в среднем масштабе.
const MARGIN: (f32, f32) = (1.5, 0.5);
/// Перепад яркости, ниже которого знак закрашивается одним цветом.
const FLAT: i32 = 18;

#[derive(Default)]
pub struct Gfx {
    /// Терминал рисует знаки по 2×4 точки.
    pub fine: bool,
    /// У каждой полосы свои клетки, чтобы потоки не ждали друг друга.
    tiles: RefCell<[Tiles; BANDS]>,
    /// Память прошлого кадра: выделять её заново каждый раз долго.
    spare: RefCell<Vec<Rgb>>,
}

impl Gfx {
    /// Новая карта: нарисовать всё заново.
    pub fn stale(&self) {
        self.tiles.borrow_mut().iter_mut().for_each(|t| t.kept.clear());
    }

    /// Изменилась одна клетка: её тень и кромки видны и на соседних.
    pub fn changed(&self, (x, y): (i32, i32)) {
        for t in self.tiles.borrow_mut().iter_mut() {
            t.kept.retain(|at, _| (at.0 - x).abs() > 1 || (at.1 - y).abs() > 1);
        }
    }

    /// `big` — крупно, иначе так, чтобы был виден весь обзор самого зоркого танка.
    pub fn draw(&self, buf: &mut Buffer, area: Rect, m: &Match, me: u32, big: bool) {
        let (Some(map), Some(s)) = (&m.map, &m.snap) else { return };
        // Знак вдвое выше своей ширины, поэтому считаем в половинах знака.
        let (cols, rows) = (area.width as i32, area.height as i32 * 2);
        let side = if big {
            (cols / VIEW.0).min(rows / VIEW.1).clamp(*SIDE.start(), *SIDE.end())
        } else {
            side(cols, rows)
        };
        let ts = side * DOTS;
        let (w, h) = (cols * DOTS, rows * DOTS);
        let origin = |cam: f32, look: f32, view: i32, tiles: u16| {
            let look = if big { 0.0 } else { lead(look / TILE as f32, view as f32 / ts as f32) };
            let size = tiles as i32 * ts;
            let at = if size <= view {
                (size - view) / 2
            } else {
                let at = snap((cam / TILE as f32 + look) * ts as f32) + ts / 2 - view / 2;
                at.clamp(-ts / 3, size + ts / 3 - view)
            };
            snap(at as f32)
        };
        let (ox, oy) = (origin(m.cam.0, m.look.0, w, map.w), origin(m.cam.1, m.look.1, h, map.h));
        let mut px = self.spare.take();
        px.clear();
        px.resize((w * h) as usize, VOID);
        // Полоса — целое число строк терминала.
        let band = (area.height as usize).div_ceil(BANDS).max(1) * 2 * DOTS as usize;
        let mut tiles = self.tiles.borrow_mut();
        std::thread::scope(|threads| {
            for (i, (px, tiles)) in px.chunks_mut(band * w as usize).zip(tiles.iter_mut()).enumerate() {
                let h = px.len() as i32 / w;
                let mut img = Img { w, h, ts, ox, oy: oy + (i * band) as i32, fine: self.fine, px };
                threads.spawn(move || img.scene(tiles, m, map, s, me));
            }
        });
        for row in 0..area.height {
            for col in 0..area.width {
                let dot = (row as usize * 2 * w as usize + col as usize) * DOTS as usize;
                let (symbol, ink, back) = match self.fine {
                    true => sharp(&px[dot..], w as usize),
                    false => shrink(quarters(&px[dot..], w as usize)),
                };
                buf[(area.x + col, area.y + row)].set_symbol(symbol).set_fg(color(ink)).set_bg(color(back));
            }
        }
        *self.spare.borrow_mut() = px;

        let half = |(x, y): (f32, f32)| ((x as i32).div_euclid(DOTS), (y as i32).div_euclid(DOTS));
        let place = |t: &TankView| half(screen(ts, ox, oy, tank_pos(m, t)));
        let calls: Vec<_> =
            calls(m).map(|(c, (x, y), age)| (c, half(screen(ts, ox, oy, (x + 0.5, y + 0.5))), age)).collect();
        labels(buf, area, m, me, side, place, &calls);
    }
}

/// Сторона клетки, при которой обзор самого зоркого танка помещается на экране.
fn side(cols: i32, rows: i32) -> i32 {
    let view = Class::ALL.iter().map(|c| c.stats().view).max().unwrap_or(0);
    let need = view as f32 / TILE as f32 + MARGIN.0 + MARGIN.1;
    ((cols.min(rows) as f32 / need) as i32).clamp(4, TILE)
}

/// На сколько клеток сдвинуть камеру вперёд, чтобы конец взгляда был на экране,
/// а танк не ушёл за край. `view` — сколько клеток видно.
fn lead(look: f32, view: f32) -> f32 {
    let half = view / 2.0;
    (look.abs() + MARGIN.1 - half).clamp(0.0, (half - MARGIN.0).max(0.0)).copysign(look)
}

/// Всё движется по половинам знака: мельче — только мельтешение и лишние данные.
fn snap(dots: f32) -> i32 {
    (dots / DOTS as f32).round() as i32 * DOTS
}

/// Средние цвета четвертей знака: сверху слева, сверху справа, снизу слева, снизу справа.
fn quarters(px: &[Rgb], w: usize) -> [[i32; 3]; 4] {
    const N: usize = DOTS as usize;
    let mut sum = [[0; 3]; 4];
    for y in 0..2 * N {
        for (x, p) in px[y * w..y * w + N].iter().enumerate() {
            let q = &mut sum[y / N * 2 + x * 2 / N];
            (0..3).for_each(|i| q[i] += p[i] as i32);
        }
    }
    sum.map(|q| q.map(|v| v / (N * N / 2) as i32))
}

/// Знак и два цвета, которые лучше всего передают четыре четверти.
fn shrink(q: [[i32; 3]; 4]) -> (&'static str, Rgb, Rgb) {
    // Бит — четверть чернилами; остальные сочетания — те же наоборот.
    const SHAPES: [(&str, u8); 7] = [
        ("▀", 0b0011),
        ("▌", 0b0101),
        ("▚", 0b1001),
        ("▘", 0b0001),
        ("▝", 0b0010),
        ("▖", 0b0100),
        ("▗", 0b1000),
    ];
    let mean = |mask: u8| {
        let mut sum = [0; 3];
        (0..4).filter(|i| mask >> i & 1 == 1).for_each(|i| (0..3).for_each(|k| sum[k] += q[i][k]));
        sum.map(|v| v / mask.count_ones() as i32)
    };
    // Шаг 4 на глаз не виден, зато соседние знаки чаще совпадают.
    let rgb = |c: [i32; 3]| c.map(|v| ((v + 2).min(255) & !3) as u8);
    let spread = (0..3).map(|k| {
        let line = q.map(|c| c[k]);
        line.iter().max().unwrap() - line.iter().min().unwrap()
    });
    if spread.max().unwrap() < FLAT {
        let all = rgb(mean(0b1111));
        return ("▀", all, all);
    }
    let error = |mask: u8| {
        let (a, b) = (mean(mask), mean(!mask & 0b1111));
        let miss = |i: usize| {
            let near = if mask >> i & 1 == 1 { a } else { b };
            (0..3).map(|k| (q[i][k] - near[k]).pow(2)).sum::<i32>()
        };
        (0..4).map(miss).sum::<i32>()
    };
    let (symbol, mask) = SHAPES.into_iter().min_by_key(|(_, mask)| error(*mask)).unwrap();
    (symbol, rgb(mean(mask)), rgb(mean(!mask & 0b1111)))
}

/// Все точки знака по отдельности: делим их на светлые и тёмные там, где
/// ошибка меньше.
fn sharp(px: &[Rgb], w: usize) -> (&'static str, Rgb, Rgb) {
    let dots: [[i32; 3]; 8] = std::array::from_fn(|i| px[i / 2 * w + i % 2].map(i32::from));
    let spread = |k: usize| {
        let line = dots.map(|c| c[k]);
        line.iter().max().unwrap() - line.iter().min().unwrap()
    };
    let main = (0..3).max_by_key(|k| spread(*k)).unwrap();
    let rgb = |c: [i32; 3]| c.map(|v| ((v + 2).min(255) & !3) as u8);
    let mean = |mask: u8| {
        let mut sum = [0; 3];
        (0..8).filter(|i| mask >> i & 1 == 1).for_each(|i| (0..3).for_each(|k| sum[k] += dots[i][k]));
        sum.map(|v| v / (mask.count_ones() as i32).max(1))
    };
    if spread(main) < FLAT {
        let all = rgb(mean(255));
        return ("▀", all, all);
    }
    let mut order: [usize; 8] = std::array::from_fn(|i| i);
    order.sort_by_key(|i| dots[*i][main]);
    let (mut mask, mut best) = (0, (i32::MAX, 0));
    for i in &order[..7] {
        mask |= 1u8 << i;
        let (a, b) = (mean(mask), mean(!mask));
        let miss = |i: usize| {
            let near = if mask >> i & 1 == 1 { a } else { b };
            (0..3).map(|k| (dots[i][k] - near[k]).pow(2)).sum::<i32>()
        };
        best = best.min(((0..8).map(miss).sum(), mask));
    }
    let mask = if dots::symbol(best.1).is_some() { best.1 } else { !best.1 };
    (dots::symbol(mask).unwrap_or(" "), rgb(mean(mask)), rgb(mean(!mask)))
}

/// Танки 4×4, как `world::SPRITES`: 1 — гусеница, 2 — корпус, 3 — башня и ствол.
/// Своего рисунка у механика в терминале нет.
pub fn look(class: Class) -> usize {
    if class == Class::Mechanic {
        Class::Medium as usize
    } else {
        class as usize
    }
}

const TINY: [[[u8; 4]; 4]; 3] = [
    [[3, 2, 2, 3], [1, 3, 3, 1], [1, 3, 3, 1], [1, 2, 2, 1]],
    [[0, 3, 3, 0], [1, 3, 3, 1], [1, 3, 3, 1], [1, 2, 2, 1]],
    [[0, 3, 3, 0], [1, 2, 2, 1], [1, 3, 3, 1], [1, 2, 2, 1]],
];

/// Танки 8×8 для знаков 2×4, носом вверх; первые две строки — ствол перед танком.
#[rustfmt::skip]
const SMALL: [[&[u8; 8]; 10]; 3] = [
    [b"........", b"........",
     b"13322331", b"13322331", b"13322331", b"13333331", b"12333321", b"12333321", b"12222221", b"12222221"],
    [b"........", b"...33...",
     b"11233211", b"11233211", b"11233211", b"11333311", b"11333311", b"11333311", b"11222211", b"11222211"],
    [b"...33...", b"...33...",
     b"1..33..1", b"11.33.11", b"11233211", b"11233211", b"11333311", b"11333311", b"11222211", b"11222211"],
];

/// Какая точка рисунка 8×8 стоит на месте `i` при стороне клетки `n`.
fn stretch(i: i32, n: i32) -> i32 {
    match n {
        // Расширяем корпус, а не гусеницы и ствол, чтобы танк остался ровным.
        10 if (0..10).contains(&i) => [0, 1, 2, 2, 3, 4, 5, 5, 6, 7][i as usize],
        10 if i >= 10 => 8,
        _ => i,
    }
}

/// Нарисованные клетки: место и время, для которого они верны.
#[derive(Default)]
struct Tiles {
    ts: i32,
    kept: HashMap<(i32, i32), (u32, Vec<Rgb>)>,
}

impl Tiles {
    fn get(&mut self, map: &MapData, at: (i32, i32), ts: i32, fine: bool, tick: u32) -> &[Rgb] {
        if self.ts != ts {
            self.ts = ts;
            self.kept.clear();
        }
        let time = if tiles::moving(map.tile(at.0, at.1)) { tick / 4 } else { 0 };
        let kept = self.kept.entry(at).or_insert((u32::MAX, vec![]));
        if kept.0 != time {
            // В мелкой клетке дорога каждая точка, в крупной тонкие линии рябят.
            // Грани стали мельче знака спутались бы: в нём только два цвета.
            let detailed = fine && ts <= TILE * DOTS && map.tile(at.0, at.1) != Tile::Steel;
            let grain = if detailed { ts } else { ts / DOTS };
            let k = |i: i32| (i as f32 + 0.5) / ts as f32;
            let dot = |i: i32| rgb(tiles::tile(map, at, (k(i % ts), k(i / ts)), grain, time as f32 * 0.4));
            *kept = (time, (0..ts * ts).map(dot).collect());
        }
        &kept.1
    }
}

fn tank_pos(m: &Match, t: &TankView) -> (f32, f32) {
    m.tanks.get(&t.id).copied().unwrap_or((t.x as f32, t.y as f32))
}

/// Расстояние до прямоугольника со скруглением `r`; внутри отрицательное.
fn slab((x, y): (f32, f32), (cx, cy): (f32, f32), (hw, hh): (f32, f32), r: f32) -> f32 {
    let (dx, dy) = ((x - cx).abs() - hw + r, (y - cy).abs() - hh + r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// Угол мирового пикселя на экране.
fn screen(ts: i32, ox: i32, oy: i32, (x, y): (f32, f32)) -> (f32, f32) {
    let k = ts as f32 / TILE as f32;
    ((snap(x * k) - ox) as f32, (snap(y * k) - oy) as f32)
}

/// Полоса кадра. Всё, что за её краями, обрезается.
struct Img<'a> {
    w: i32,
    h: i32,
    /// Сторона клетки в точках.
    ts: i32,
    ox: i32,
    oy: i32,
    fine: bool,
    px: &'a mut [Rgb],
}

type Call = (TeamCall, (f32, f32), f32);

/// Метки: что, где в мире и сколько секунд назад.
fn calls(m: &Match) -> impl Iterator<Item = Call> + '_ {
    m.calls.iter().map(|(id, (born, call, at))| {
        // «Помогите» едет вместе с тем, кто зовёт.
        let half = (TANK / 2) as f32;
        let tank = m.tanks.get(id).filter(|_| *call == TeamCall::Help);
        (*call, tank.map_or(*at, |p| (p.0 + half, p.1 + half)), born.elapsed().as_secs_f32())
    })
}

impl Img<'_> {
    fn at(&self, at: (f32, f32)) -> (f32, f32) {
        screen(self.ts, self.ox, self.oy, at)
    }

    fn center(&self, x: f32, y: f32) -> (f32, f32) {
        self.at((x + 0.5, y + 0.5))
    }

    /// Обходит точки в квадрате вокруг центра. `f` получает смещение от центра
    /// в клетках и возвращает цвет с непрозрачностью.
    fn paint(&mut self, (cx, cy): (f32, f32), radius: f32, mut f: impl FnMut(f32, f32) -> (V, f32)) {
        let r = radius * self.ts as f32;
        let (x0, x1) = (((cx - r) as i32).max(0), ((cx + r) as i32 + 1).min(self.w));
        let (y0, y1) = (((cy - r) as i32).max(0), ((cy + r) as i32 + 1).min(self.h));
        let k = 1.0 / self.ts as f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let (col, a) = f((x as f32 + 0.5 - cx) * k, (y as f32 + 0.5 - cy) * k);
                if a > 0.0 {
                    let p = &mut self.px[(y * self.w + x) as usize];
                    *p = rgb(mix(v(*p), col, a.min(1.0)));
                }
            }
        }
    }

    fn glow(&mut self, (cx, cy): (f32, f32), radius: f32, col: Rgb, power: f32) {
        let r = radius * self.ts as f32;
        let (x0, x1) = (((cx - r) as i32).max(0), ((cx + r) as i32 + 1).min(self.w));
        let (y0, y1) = (((cy - r) as i32).max(0), ((cy + r) as i32 + 1).min(self.h));
        for y in y0..y1 {
            for x in x0..x1 {
                let far = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) / r;
                if far < 1.0 {
                    let k = power * (1.0 - far) * (1.0 - far);
                    let p = &mut self.px[(y * self.w + x) as usize];
                    *p = std::array::from_fn(|i| (p[i] as f32 * (1.0 + k) + col[i] as f32 * 0.4 * k) as u8);
                }
            }
        }
    }

    fn rect(&mut self, (x, y): (f32, f32), (w, h): (f32, f32), col: Rgb, a: f32) {
        let (x0, x1) = ((x.round() as i32).max(0), ((x + w).round() as i32).min(self.w));
        let (y0, y1) = ((y.round() as i32).max(0), ((y + h).round() as i32).min(self.h));
        for y in y0..y1 {
            for x in x0..x1 {
                let p = &mut self.px[(y * self.w + x) as usize];
                *p = crate::world::mix(*p, col, a);
            }
        }
    }

    fn scene(&mut self, kept: &mut Tiles, m: &Match, map: &MapData, s: &Snapshot, me: u32) {
        let ts = self.ts;
        let unit = ts as f32 / TILE as f32;
        let time = s.tick as f32 / TICK_RATE as f32;
        // Рамка карты и сами клетки.
        let edge = (ts / 6).max(1) as f32;
        let (mw, mh) = ((map.w as i32 * ts) as f32, (map.h as i32 * ts) as f32);
        let corner = (-self.ox as f32 - edge, -self.oy as f32 - edge);
        let (fw, fh) = (mw + 2.0 * edge, mh + 2.0 * edge);
        let (right, bottom) = (corner.0 + fw - edge, corner.1 + fh - edge);
        for (at, size) in [
            (corner, (fw, edge)),
            (corner, (edge, fh)),
            ((corner.0, bottom), (fw, edge)),
            ((right, corner.1), (edge, fh)),
        ] {
            self.rect(at, size, [90, 96, 120], 1.0);
        }
        let cols =
            self.ox.div_euclid(ts).max(0)..=((self.ox + self.w - 1).div_euclid(ts)).min(map.w as i32 - 1);
        let rows =
            self.oy.div_euclid(ts).max(0)..=((self.oy + self.h - 1).div_euclid(ts)).min(map.h as i32 - 1);
        for ty in rows {
            for tx in cols.clone() {
                let tile = kept.get(map, (tx, ty), ts, self.fine, s.tick);
                let (x, y) = (tx * ts - self.ox, ty * ts - self.oy);
                let (from, to) = ((-x).max(0), ts.min(self.w - x));
                for row in (-y).max(0)..ts.min(self.h - y) {
                    let at = ((y + row) * self.w + x) as isize;
                    let line = &tile[(row * ts + from) as usize..(row * ts + to) as usize];
                    let begin = (at + from as isize) as usize;
                    self.px[begin..begin + line.len()].copy_from_slice(line);
                }
            }
        }
        for ((wx, wy), dark) in m.trail.iter(Instant::now()) {
            let under = map.tile(wx.div_euclid(TILE), wy.div_euclid(TILE));
            if matches!(under, Tile::Floor | Tile::Road | Tile::Mud | Tile::Ramp) {
                let (a, b) = (self.at((wx as f32, wy as f32)), self.at((wx as f32 + 1.0, wy as f32 + 1.0)));
                self.rect(a, (b.0 - a.0, b.1 - a.1), VOID, dark);
            }
        }
        for (base, col) in m.bases.iter().zip([RED, BLUE]) {
            if let Some((x, y)) = base {
                let col = v(col);
                self.paint(self.center(*x as f32, *y as f32), 1.6, |x, y| {
                    let d = slab((x, y), (0.0, 0.0), (1.5, 1.5), 0.25);
                    let line = step(0.07, 0.03, (d + 0.05).abs());
                    (col, if d < 0.0 { line.max(0.18) } else { 0.0 })
                });
            }
        }
        self.points(s);
        if let Some(((tx, ty), done)) = s.you.site {
            let (x, y) = self.at(((tx as i32 * TILE) as f32, (ty as i32 * TILE) as f32));
            let (side, ready) = (ts as f32, ts as f32 * done as f32 / 100.0);
            let col = pickup_color(PickupKind::Supplies);
            self.rect((x, y), (side, side), col, 0.25);
            self.rect((x, y + side - ready), (side, ready), col, 0.75);
        }
        for p in &s.pickups {
            self.pickup(p, time);
        }
        if let Some(z) = s.zone {
            let (a, b) =
                (self.at((z.x0 as f32, z.y0 as f32)), self.at((z.x1 as f32 + 1.0, z.y1 as f32 + 1.0)));
            for y in (-self.oy).max(0)..(mh as i32 - self.oy).min(self.h) {
                for x in (-self.ox).max(0)..(mw as i32 - self.ox).min(self.w) {
                    let (fx, fy) = (x as f32, y as f32);
                    if fx < a.0 || fx >= b.0 || fy < a.1 || fy >= b.1 {
                        let k = ((x + self.ox + y + self.oy) as f32 / (ts as f32 * 1.6) + time * 0.6).fract();
                        let p = &mut self.px[(y * self.w + x) as usize];
                        *p = crate::world::mix(*p, [220, 30, 70], if k < 0.25 { 0.55 } else { 0.32 });
                    }
                }
            }
        }

        // Огонь подсвечивает землю, танки рисуются поверх.
        for b in &s.bullets {
            self.glow(self.center(b.x as f32, b.y as f32), 1.5, [255, 170, 70], 0.6);
        }
        for (born, f) in &m.fx {
            let (radius, life, col) = fx_look(f.kind);
            let left = 1.0 - born.elapsed().as_secs_f32() / life;
            if left > 0.0 {
                self.glow(self.center(f.x as f32, f.y as f32), 0.5 * radius, col, 1.6 * left);
            }
        }
        for t in &s.tanks {
            self.tank(m, map, t, me, time);
        }
        for b in &s.bullets {
            let (dx, dy) = b.dir.delta();
            let (dx, dy) = (dx as f32, dy as f32);
            let core = if b.heavy { [255.0, 120.0, 255.0] } else { [255.0, 252.0, 214.0] };
            self.paint(self.center(b.x as f32, b.y as f32), 1.1, |x, y| {
                let (along, aside) = (x * dx + y * dy, (x * dy + y * dx).abs());
                let shell = ((along / 0.24).powi(2) + (aside / 0.14).powi(2)).sqrt();
                let tail = (1.0 + along).clamp(0.0, 1.0); // к хвосту сходит на нет
                let flame = step(0.14 * tail, 0.04 * tail, aside) * tail * tail * 0.85;
                let flame = if along < 0.0 { flame } else { 0.0 };
                let hit = step(1.15, 0.85, shell);
                (mix([255.0, 140.0, 50.0], core, hit.max(tail - 0.5)), hit.max(flame))
            });
        }
        for f in &s.flags {
            self.flag(m, f, time);
        }
        for (born, f) in &m.fx {
            self.blast(f, born.elapsed().as_secs_f32());
        }
        self.fog(&m.fog, map);

        for (call, (x, y), age) in calls(m) {
            // Уголки сжимаются к месту, как прицел.
            let r = 1.1 + 0.9 * (1.0 - age.fract());
            let col = v(call_color(call));
            self.paint(self.center(x, y), r + 0.1, |x, y| {
                let (a, b) = (x.abs().min(y.abs()), x.abs().max(y.abs()));
                (col, if a > r * 0.5 { step(1.6 / unit / 5.0, 0.0, (b - r).abs()) } else { 0.0 })
            });
        }
    }

    fn points(&mut self, s: &Snapshot) {
        for (i, p) in s.points.iter().enumerate() {
            let at = self.at((p.x2 as f32 / 2.0 + 0.5, p.y2 as f32 / 2.0 + 0.5));
            let (progress, part) = points::fill(p);
            let base = points::team_color(p.owner);
            let blink = p.contested && s.tick / 6 % 2 == 0;
            let r = POINT_RADIUS as f32 / TILE as f32;
            let letter = points::FONT.get(i).copied().unwrap_or_default();
            self.paint(at, r + 0.1, |x, y| {
                let d = x.hypot(y);
                let ring = step(0.13, 0.08, (d - r + 0.13).abs());
                let (gx, gy) = (((x + 0.6) / 0.4).floor(), ((y + 1.0) / 0.4).floor());
                let ink = (0.0..3.0).contains(&gx)
                    && (0.0..5.0).contains(&gy)
                    && letter[gy as usize] >> (2 - gx as usize) & 1 == 1;
                match () {
                    _ if ink => (mix(v(base), [255.0; 3], 0.35), 0.6),
                    _ if ring > 0.0 => {
                        // Кольцо заполняется по часовой стрелке, начиная сверху.
                        let done = (x.atan2(-y) / std::f32::consts::TAU).rem_euclid(1.0) < part;
                        let (col, a) = match () {
                            _ if blink => (points::ALARM, 0.9),
                            _ if done => (progress, 0.9),
                            _ => ([136, 138, 156], 0.55),
                        };
                        (v(col), a * ring)
                    }
                    _ if d < r => (v(base), if p.owner == Team::Solo { 0.07 } else { 0.16 }),
                    _ => (VOID.map(f32::from), 0.0),
                }
            });
        }
    }

    fn pickup(&mut self, p: &PickupView, time: f32) {
        let at = self.center(p.x as f32, p.y as f32);
        let (col, icon) = (pickup_color(p.kind), pickup_icon(p.kind));
        self.glow(at, 1.0, col, 0.5 + 0.25 * (time * 5.0).sin());
        let light = v(col);
        // Мелкий значок — ровно по пикселям; в клетке 4×4 он прижат к верху.
        let (cell, rise) = if self.ts == 4 * DOTS { (0.25, 2.0) } else { (0.2, 1.5) };
        let (cell, half, round) = if self.ts <= TILE * DOTS { (cell, 0.5, 0.0) } else { (0.18, 0.42, 0.12) };
        self.paint(at, 0.55, |x, y| {
            let box_ = slab((x, y), (0.0, 0.0), (half, half), round);
            let (gx, gy) = ((x / cell) + 1.5, (y / cell) + rise);
            let ink = (0.0..3.0).contains(&gx)
                && (0.0..3.0).contains(&gy)
                && icon[gy as usize] >> (2 - gx as usize) & 1 == 1;
            let col = match () {
                _ if ink => mul(light, 1.1 - 0.4 * y),
                _ if box_ > -0.06 && round > 0.0 => mul(light, 0.85),
                _ if round == 0.0 => mix([22.0, 24.0, 34.0], light, 0.35),
                _ => mix([22.0, 24.0, 34.0], light, 0.18 - 0.15 * y),
            };
            (col, step(0.02, -0.02, box_))
        });
    }

    fn flag(&mut self, m: &Match, f: &FlagView, time: f32) {
        // Флаг в руках едет вместе с танком, а не по округлённой точке.
        let half = (TANK / 2) as f32;
        let held = f.carrier.and_then(|id| m.tanks.get(&id)).map(|p| (p.0 + half, p.1 + half));
        let (x, y) = held.unwrap_or((f.x as f32, f.y as f32));
        let (cx, cy) = self.center(x, y);
        let up = if f.carrier.is_some() { 0.7 } else { 0.2 };
        let col = v(if f.team == Team::Red { RED } else { BLUE });
        self.paint((cx, cy - up * self.ts as f32), 1.0, |x, y| {
            let pole = slab((x, y), (-0.3, 0.0), (0.045, 0.7), 0.03);
            if pole < 0.0 {
                return ([232.0, 232.0, 236.0], 1.0);
            }
            let wind = x * 7.0 - time * 7.0;
            let sag = wind.sin() * 0.07 * (x + 0.3);
            let cloth = slab((x, y - sag), (0.11, -0.4), (0.38, 0.27), 0.02);
            (mul(col, 1.0 + 0.22 * wind.cos()), step(0.02, -0.02, cloth))
        });
    }

    fn tank(&mut self, m: &Match, map: &MapData, t: &TankView, me: u32, time: f32) {
        let ts = self.ts as f32;
        let (x0, y0) = self.at(tank_pos(m, t));
        if x0 < -2.0 * ts || y0 < -2.0 * ts || x0 > self.w as f32 + ts || y0 > self.h as f32 + ts {
            return;
        }
        let at = (x0 + ts / 2.0, y0 + ts / 2.0);
        let mut body = v(player_color(t.id, t.team, me));
        if t.protected {
            body = mix(body, [255.0; 3], 0.3 + 0.3 * (time * 14.0).sin());
        }
        let top = if t.id == me { [255.0, 226.0, 110.0] } else { mix(body, [255.0; 3], 0.38) };
        // Смещение экрана -> оси танка: вправо от хода и назад по ходу.
        let turn = |x: f32, y: f32| match t.dir {
            Dir::Up => (x, y),
            Dir::Down => (-x, -y),
            Dir::Left => (-y, x),
            Dir::Right => (y, -x),
        };
        let (path, back) = match t.dir {
            Dir::Up => (y0 + self.oy as f32, 1.0),
            Dir::Down => (y0 + self.oy as f32, -1.0),
            Dir::Left => (x0 + self.ox as f32, 1.0),
            Dir::Right => (x0 + self.ox as f32, -1.0),
        };
        let path = path / ts * back;
        let class = t.class;
        let (tight, fine) = (self.ts <= TILE * DOTS, self.fine);
        // Части танка: гусеницы, корпус, башня, стволы.
        let tracks = |x: f32, y: f32| slab((x.abs(), y), (0.375, 0.0), (0.125, 0.5), 0.0);
        let hull = |x: f32, y: f32| match class {
            // У снайпера нос сужается.
            Class::Sniper => slab((x * (1.0 + 0.5 * (0.1 - y).max(0.0)), y), (0.0, 0.03), (0.3, 0.44), 0.06),
            Class::Assault => slab((x, y), (0.0, 0.0), (0.31, 0.47), 0.03),
            Class::Medium | Class::Mechanic => slab((x, y), (0.0, 0.02), (0.31, 0.45), 0.12),
        };
        let turret = |x: f32, y: f32| match class {
            Class::Assault => slab((x, y), (0.0, 0.1), (0.19, 0.19), 0.0),
            Class::Medium | Class::Mechanic => x.hypot(y - 0.06) - 0.21,
            Class::Sniper => slab((x, y), (0.0, 0.14), (0.16, 0.19), 0.03),
        };
        let barrel = |x: f32, y: f32| match class {
            Class::Assault => slab((x.abs(), y), (0.1875, -0.3), (0.0625, 0.24), 0.0),
            Class::Medium | Class::Mechanic => slab((x, y), (0.0, -0.34), (0.11, 0.24), 0.0),
            Class::Sniper => slab((x, y), (0.0, -0.42), (0.1, 0.4), 0.0),
        };
        // В мелкой клетке — готовый рисунок 5×5 или 4×4: фигуры там расплываются.
        let n = if self.fine { self.ts } else { self.ts / DOTS };
        let pixel = |x: f32, y: f32| {
            let whole = |v: f32| ((v + 0.5) * n as f32).floor() as i32;
            match (whole(x), whole(y)) {
                (x, y) if fine => {
                    let line = SMALL[look(class)].get((stretch(y, n) + 2) as usize);
                    let dot = line.and_then(|l| l.get(stretch(x, n) as usize));
                    dot.map_or(0, |d| d.saturating_sub(b'0'))
                }
                (x, -1) if class == Class::Sniper && (x == n / 2 || x == (n - 1) / 2) => 3,
                (x @ 0..4, y @ 0..4) if n == 4 => TINY[look(class)][y as usize][x as usize],
                (x, y) if (0..TILE).contains(&x) && (0..TILE).contains(&y) => {
                    sprite(class, Dir::Up, x, y, TILE)
                }
                _ => 0,
            }
        };
        let outline = |x: f32, y: f32| {
            if tight {
                let r = 0.6 / n as f32;
                let near = [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)];
                let near = near.iter().any(|(dx, dy)| pixel(x + dx, y + dy) > 0);
                return if near { 0.0 } else { 1.0 };
            }
            tracks(x, y).min(hull(x, y)).min(barrel(x, y))
        };
        // Под листвой и мостом танк виден слабее.
        let (sx, sy, side) = (self.ox as f32 + at.0, self.oy as f32 + at.1, ts);
        let seen = |x: f32, y: f32| {
            let cell = ((sx / side + x).floor() as i32, (sy / side + y).floor() as i32);
            match map.tile(cell.0, cell.1) {
                Tile::Bush => 0.5,
                _ if under_span(map, cell, t.up) => 0.45,
                _ => 1.0,
            }
        };
        let cell_dots = self.ts;
        let solid = if t.ghost { 0.4 } else { 1.0 };
        // Тёмный контур и тень справа снизу отделяют танк от любой земли.
        self.paint(at, 1.0, |x, y| {
            let ((a, b), (c, d)) = (turn(x, y), turn(x - 0.08, y - 0.1));
            let near = outline(a, b) < 1.5 / side || outline(c, d) < 0.5 / side;
            (v(VOID), if near { 0.75 * solid * seen(x, y) } else { 0.0 })
        });
        // Доля точки, занятая фигурой: края без зубцов.
        let cover = |d: f32| (0.5 - d * ts).clamp(0.0, 1.0);
        self.paint(at, 0.85, |x, y| {
            let (a, b) = turn(x, y);
            if tight {
                let rows = (cell_dots / DOTS) as f32;
                let link = ((b + path) * rows).rem_euclid(2.0) < 1.0;
                let c = match pixel(a, b) {
                    0 => return (body, 0.0),
                    1 => mul(body, if link { 0.32 } else { 0.55 }),
                    2 => mul(body, 0.9),
                    _ => top,
                };
                return (c, solid * seen(x, y));
            }
            let (tr, hu, tu, ba) = (tracks(a, b), hull(a, b), turret(a, b), barrel(a, b));
            let alpha = cover(tr.min(hu).min(ba));
            if alpha == 0.0 {
                return (body, 0.0);
            }
            // Кромка фигуры: со стороны света (слева сверху) блик, с другой тень.
            let edge = |d: f32, hi: f32, lo: f32| match () {
                _ if d < -2.2 / side => 1.0,
                _ if x + y < 0.0 => hi,
                _ => lo,
            };
            // Траки стоят на земле, танк едет над ними.
            let link = ((b + path) * 4.0).rem_euclid(1.0);
            let mut c = mul(body, if link < 0.5 { 0.3 } else { 0.52 });
            c = mix(c, mul(body, 0.95 * edge(hu, 1.2, 0.75)), cover(hu));
            // Башня и ствол обведены тенью, иначе сливаются с корпусом.
            let gun = tu.min(ba);
            if gun < 0.8 / side {
                c = mix(c, mul(body, 0.5), cover(hu));
            }
            c = mix(c, mul(top, edge(tu, 1.0, 0.86)), cover(gun));
            if tu < 0.0 && a.hypot(b - 0.1) < 0.08 {
                c = mul(top, 0.6); // люк
            }
            (c, alpha * solid * seen(x, y))
        });
        if t.shield {
            self.paint(at, 1.0, |x, y| {
                let d = x.hypot(y);
                let shine = 0.7 + 0.3 * (y.atan2(x) * 3.0 + time * 5.0).sin();
                let a = step(0.09, 0.0, (d - 0.8).abs()) * shine;
                ([110.0, 235.0, 255.0], a.max(if d < 0.8 { 0.14 } else { 0.0 }))
            });
        }
        // Полоска здоровья.
        let max = class.stats().hp as i32;
        let full = match t.hp as i32 * 3 / max {
            0 | 1 => [230, 60, 60],
            2 => [250, 200, 60],
            _ => [90, 220, 100],
        };
        // Ровно в точках экрана: иначе полоска мажется на две строки.
        let (high, gap) = (DOTS as f32, 1.0);
        let (left, y) = (x0 + 1.0, y0 - if tight { 2.0 } else { 3.0 } * high);
        let width = ts - 2.0;
        self.rect((left - gap, y), (width + 2.0 * gap, high), VOID, 0.75);
        for k in 0..max {
            let one = width / max as f32;
            let col = if k < t.hp as i32 { full } else { [60, 40, 44] };
            self.rect(
                (left + one * k as f32, y),
                (one - if k + 1 < max && one >= 3.0 { gap } else { 0.0 }, high),
                col,
                1.0,
            );
        }
    }

    fn blast(&mut self, f: &Fx, age: f32) {
        let (radius, life, col) = fx_look(f.kind);
        let t = age / life;
        if t >= 1.0 {
            return;
        }
        let at = self.center(f.x as f32, f.y as f32);
        let r = (1.0 + radius * t.sqrt()) / TILE as f32;
        let col = v(col);
        let seed = (f.x as i32 * 7 + f.y as i32 * 13) as f32;
        self.paint(at, r * 1.7, |x, y| {
            let (d, turn) = (x.hypot(y), y.atan2(x));
            if f.kind == FxKind::Pickup {
                return (col, step(0.1, 0.0, (d - r).abs()) * (1.0 - t));
            }
            // Рваный край: несколько языков разной длины.
            let ragged = 1.0 + 0.16 * (turn * 5.0 + seed).sin() + 0.1 * (turn * 11.0 - seed).sin();
            let far = d / (r * ragged);
            let hot = mix([255.0, 252.0, 214.0], col, step(0.0, 0.7, far + t * 0.6));
            let smoke = mix(hot, [52.0, 44.0, 44.0], step(0.55, 1.1, far * 0.5 + t * 0.8));
            // Искры летят дальше огня.
            let ray = (turn * 4.5 + seed).cos().abs();
            let spark = step(0.985, 1.0, ray) * step(1.7, 1.3, d / r) * (1.0 - t);
            let fire = step(1.0, 0.75, far) * (1.0 - t * t);
            if fire > spark {
                (smoke, fire)
            } else {
                ([255.0, 226.0, 150.0], spark)
            }
        });
    }

    /// Туман с мягкой границей: свет перетекает между центрами клеток.
    fn fog(&mut self, fog: &Fog, map: &MapData) {
        let (ts, w, ox, oy) = (self.ts, self.w, self.ox, self.oy);
        let (tw, th) = (map.w as i32, map.h as i32);
        let light = |x: i32, y: i32| fog.light(x.clamp(0, tw - 1), y.clamp(0, th - 1));
        let split = |p: i32| {
            let q = p - ts / 2;
            (q.div_euclid(ts), step(0.3, 0.7, (q.rem_euclid(ts) as f32 + 0.5) / ts as f32))
        };
        let xs: Vec<(i32, f32)> = (0..w).map(|x| split(x + ox)).collect();
        let (from, to) = ((-ox).max(0), (tw * ts - ox).min(w));
        let shade = |y: i32, line: &mut [Rgb]| {
            let (ty, fy) = split(y + oy);
            let lit = |tx: i32| light(tx, ty) + (light(tx, ty + 1) - light(tx, ty)) * fy;
            let mut x = from;
            while x < to {
                // Внутри отрезка соседние клетки одни и те же.
                let tx = xs[x as usize].0;
                let end = ((tx + 1) * ts + ts / 2 - ox).clamp(x + 1, to);
                let (a, b) = (lit(tx), lit(tx + 1));
                if a < 1.0 || b < 1.0 {
                    let span = x as usize..end as usize;
                    for (p, (_, fx)) in line[span.clone()].iter_mut().zip(&xs[span]) {
                        // Доли по 1/256: на целых числах заметно быстрее.
                        let k = (0.6 * 256.0 * (1.0 - (a + (b - a) * fx))) as u32;
                        *p = std::array::from_fn(|i| {
                            ((p[i] as u32 * (256 - k) + VOID[i] as u32 * k) >> 8) as u8
                        });
                    }
                }
                x = end;
            }
        };
        for (row, line) in self.px.chunks_mut(w as usize).enumerate() {
            if (0..th * ts).contains(&(row as i32 + oy)) {
                shade(row as i32, line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarters_keep_shape_and_colour() {
        let (a, b) = ([200, 40, 40], [20, 20, 60]);
        assert_eq!(shrink([a, b, b, b]), ("▘", [200, 40, 40], [20, 20, 60]));
        assert_eq!(shrink([a, b, a, b]).0, "▌");
        assert_eq!(shrink([a, a, b, b]).0, "▀");
        assert_eq!(shrink([a, b, b, a]).0, "▚");
        let (_, ink, back) = shrink([[50; 3], [54; 3], [52; 3], [50; 3]]);
        assert_eq!(ink, back, "едва заметная разница не тратит трафик");
    }

    #[test]
    fn the_longest_view_fits_the_screen() {
        // Поле боя в окне 224×53: 192 знака на 86 половин.
        let (side, far) = (side(192, 86) as f32, Class::Sniper.stats().view as f32 / TILE as f32);
        for view in [192.0 / side, 86.0 / side] {
            for look in [far, -far] {
                let ahead = view / 2.0 + lead(look, view).abs();
                assert!(ahead >= far, "{view}: видно {ahead} из {far}");
                assert!(view - ahead >= 1.0, "танк на экране");
            }
        }
        assert_eq!(lead(5.0, 38.0), 0.0, "и так видно — камера стоит");
    }

    /// Любая клетка рисуется при любом размере, а края экрана ничего не ломают.
    #[test]
    fn drawing_never_leaves_the_picture() {
        let tiles: Vec<Tile> = (0..16)
            .map(|i| {
                use Tile::*;
                [
                    Floor,
                    Brick,
                    CrackedBrick,
                    Steel,
                    Water,
                    Bush,
                    Road,
                    Mud,
                    Ramp,
                    Barrel,
                    Repair,
                    PortalA,
                    PortalB,
                    PortalC,
                    Bridge,
                    Tunnel,
                ][i]
            })
            .collect();
        let high = (0..16).map(|i| i % 3 == 0).collect();
        let map = MapData { w: 4, h: 4, tiles, high, ..Default::default() };
        let mut kept = Tiles::default();
        for ts in [6, 27, 50] {
            for i in 0..16 {
                assert_eq!(
                    kept.get(&map, (i % 4, i / 4), ts, i % 2 == 0, i as u32 * 9).len(),
                    (ts * ts) as usize
                );
            }
        }
        let mut px = vec![VOID; 600];
        let mut img = Img { w: 30, h: 20, ts: 27, ox: -5, oy: 9, fine: true, px: &mut px };
        for at in [(-40.0, -40.0), (0.0, 0.0), (29.0, 19.0), (500.0, 5.0)] {
            img.paint(at, 1.5, |_, _| ([255.0; 3], 0.5));
            img.glow(at, 2.0, [255; 3], 1.0);
            img.rect(at, (90.0, 90.0), [1; 3], 0.5);
        }
        assert_eq!(img.px.len(), 600);
    }
}
