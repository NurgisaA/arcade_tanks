//! Фактуры клеток среднего и крупного масштабов: чёткий рисунок ровными пикселями, без
//! размытия. Считаются формулами под любой размер, файлов с картинками нет.

use crate::{hash, Rgb};
use protocol::motion::Ground;
use protocol::*;

pub type V = [f32; 3];

pub fn v(c: Rgb) -> V {
    c.map(f32::from)
}

pub fn mix(a: V, b: V, t: f32) -> V {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub fn mul(c: V, k: f32) -> V {
    c.map(|x| x * k)
}

pub fn rgb(c: V) -> Rgb {
    c.map(|x| x as u8) // приведение само ограничивает 0..=255
}

/// Плавный переход от 0 до 1 между `a` и `b`.
pub fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn rnd(x: i32, y: i32) -> f32 {
    (hash(x, y) & 0xffff) as f32 / 65535.0
}

/// Гладкий шум от 0 до 1.
fn noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (step(0.0, 1.0, x - ix), step(0.0, 1.0, y - iy));
    let (ix, iy) = (ix as i32, iy as i32);
    let row = |y| rnd(ix, y) + (rnd(ix + 1, y) - rnd(ix, y)) * fx;
    row(iy) + (row(iy + 1) - row(iy)) * fy
}

/// Картинка клетки зависит от времени.
pub fn moving(t: Tile) -> bool {
    matches!(t, Tile::Water | Tile::Repair) || t.is_portal()
}

/// Плиты: ровный цвет, чтобы на нём было видно танки, и тонкий шов.
fn floor(x: f32, y: f32, px: f32) -> V {
    let light = (x as i32 + y as i32) % 2 == 0;
    let c = if light { [44.0, 46.0, 57.0] } else { [49.0, 51.0, 63.0] };
    if px < 0.25 && (x.fract() < px || y.fract() < px) {
        return mul(c, if px > 0.15 { 0.9 } else { 0.8 });
    }
    if rnd((x / px) as i32, (y / px) as i32) > 0.975 {
        return mul(c, 1.3);
    }
    c
}

/// Два ряда кирпичей со сдвигом, сверху на каждом блик.
fn brick(x: f32, y: f32, px: f32, cracked: bool) -> V {
    let row = (y * 2.0).floor();
    // В самой мелкой клетке кирпич длиннее, а на шов между рядами нет места.
    let small = px >= 0.25;
    let long = if small { 1.0 } else { 2.0 };
    let bx = x * long + if row as i32 % 2 == 0 { 0.0 } else { 0.5 };
    let (u, w) = (bx.fract() / long, (y * 2.0).fract() / 2.0);
    let n = rnd((x / px) as i32, (y / px) as i32);
    if cracked && n < 0.36 {
        return [38.0, 31.0, 33.0];
    }
    if u > 1.0 / long - px || (w > 0.5 - px && !small) {
        return [92.0, 42.0, 36.0];
    }
    let tone = 0.88 + 0.2 * rnd(bx as i32, row as i32 + 977);
    let light = match () {
        _ if w < px => 1.22,
        _ if small => 0.8,
        _ => 1.0,
    };
    mul([204.0, 96.0, 56.0], tone * light)
}

fn steel(u: f32, w: f32, px: f32) -> V {
    let (near, far) = (u.min(w), 1.0 - u.max(w));
    match near.min(far) {
        d if d < px && near <= far => [214.0, 222.0, 236.0],
        d if d < px => [76.0, 83.0, 99.0],
        d if d < 2.0 * px => [148.0, 156.0, 173.0],
        // Вдавленная середина: тень сверху и слева, свет снизу и справа.
        d if d < 3.0 * px && near <= far => [98.0, 106.0, 123.0],
        d if d < 3.0 * px => [186.0, 195.0, 211.0],
        _ => [132.0, 140.0, 158.0],
    }
}

fn water(x: f32, y: f32, time: f32) -> V {
    let bend = noise(x * 0.9 + time * 0.2, y * 0.9) * 4.0;
    match (y * 6.3 + x * 1.6 + time * 0.8 + bend).sin() {
        v if v > 0.93 => [150.0, 212.0, 246.0],
        v if v > 0.45 => [54.0, 126.0, 214.0],
        _ => [35.0, 90.0, 180.0],
    }
}

/// Листва: кружки листьев трёх оттенков, верхний закрывает нижние.
fn leaves(x: f32, y: f32) -> V {
    const N: f32 = 2.6;
    let (gx, gy) = ((x * N).floor() as i32, (y * N).floor() as i32);
    let mut c = [30.0, 74.0, 36.0];
    let mut top = -1.0;
    for cy in gy - 1..=gy + 1 {
        for cx in gx - 1..=gx + 1 {
            let (jx, jy) = (rnd(cx, cy + 311), rnd(cx + 173, cy));
            let (dx, dy) = (x * N - cx as f32 - jx, y * N - cy as f32 - jy);
            let height = rnd(cx + 13, cy + 71);
            let d = dx.hypot(dy);
            if d < 0.72 && height > top {
                top = height;
                c = match dx + dy {
                    _ if d > 0.56 => [38.0, 94.0, 42.0],
                    k if k < -0.25 => [112.0, 196.0, 82.0],
                    k if k < 0.3 => [70.0, 154.0, 64.0],
                    _ => [50.0, 122.0, 52.0],
                };
            }
        }
    }
    c
}

/// Цвет точки (`u`, `w`) клетки (`tx`, `ty`): вместе с тенями и обрывами.
/// `side` — сколько ровных пикселей в клетке по стороне.
pub fn tile(map: &MapData, (tx, ty): (i32, i32), (u, w): (f32, f32), side: i32, time: f32) -> V {
    let t = map.tile(tx, ty);
    let px = 1.0 / side as f32;
    let (dx, dy) = (u - 0.5, w - 0.5);
    let d = dx.hypot(dy);
    // Рисунок — по ровным пикселям, а кругам нужна вся точность.
    let (fu, fw) = (u, w);
    let whole = |v: f32| ((v / px).floor() + 0.5) * px;
    let (u, w) = (whole(u), whole(w));
    let (x, y) = (tx as f32 + u, ty as f32 + w);
    let same = |ox: i32, oy: i32, kind: Tile| map.tile(tx + ox, ty + oy) == kind;
    // Насколько точка близка к краю, за которым клетка другого вида.
    let border = |kind: Tile| {
        let mut m: f32 = 1.0;
        for (ox, oy, gap) in [(-1, 0, u), (1, 0, 1.0 - u), (0, -1, w), (0, 1, 1.0 - w)] {
            if !same(ox, oy, kind) {
                m = m.min(gap);
            }
        }
        m
    };
    let ground = floor(x, y, px);
    let mut c = match t {
        Tile::Floor => ground,
        Tile::Brick | Tile::CrackedBrick => brick(x, y, px, t == Tile::CrackedBrick),
        Tile::Steel => steel(u, w, px),
        // Кирпич в стальной обвязке: рама и крест с заклёпками.
        Tile::Heavy => {
            let edge = u.min(1.0 - u).min(w).min(1.0 - w);
            let cross = dx.abs().min(dy.abs());
            match (edge < 0.16, cross < 0.1) {
                (true, true) => [226.0, 232.0, 244.0],
                (true, _) if edge < px => [70.0, 76.0, 92.0],
                (true, _) | (_, true) => [150.0, 158.0, 178.0],
                _ => mul(brick(x, y, px, false), 0.85),
            }
        }
        Tile::Water if border(Tile::Water) < px => [128.0, 186.0, 222.0],
        Tile::Water => water(x, y, time),
        Tile::Bush => {
            // Край куста неровный, под ним видна земля.
            let bare = border(Tile::Bush) < px && rnd((x / px) as i32, (y / px) as i32) < 0.4;
            if bare {
                mul(ground, 0.7)
            } else {
                leaves(x, y)
            }
        }
        Tile::Road if border(Tile::Road) < px => [122.0, 114.0, 98.0],
        Tile::Road => match rnd((x / px) as i32, (y / px) as i32) {
            n if n > 0.95 => [104.0, 99.0, 93.0],
            n if n < 0.05 => [70.0, 67.0, 66.0],
            _ => [84.0, 80.0, 78.0],
        },
        Tile::Mud => match noise(x * 3.4, y * 3.4) {
            n if n > 0.66 => [118.0, 90.0, 58.0],
            n if n > 0.36 => [88.0, 65.0, 40.0],
            _ => [66.0, 48.0, 31.0],
        },
        // Рифлёный настил: косые полосы.
        Tile::Ramp if ((u + w) * 2.0).fract() < 0.5 => [142.0, 131.0, 106.0],
        Tile::Ramp => [94.0, 87.0, 80.0],
        Tile::Barrel => {
            let light = if dx + dy < -0.22 { 1.25 } else { 1.0 };
            match d {
                // Знак опасности.
                d if d < 0.15 => [255.0, 220.0, 86.0],
                d if d < 0.28 => mul([222.0, 60.0, 42.0], light),
                d if d < 0.36 => [140.0, 34.0, 30.0],
                d if d < 0.47 => mul([210.0, 60.0, 44.0], light),
                _ => mul(ground, 0.7),
            }
        }
        Tile::Repair => {
            let glow = 0.8 + 0.2 * (time * 1.3).sin();
            let (a, b) = (dx.abs().min(dy.abs()), dx.abs().max(dy.abs()));
            match () {
                _ if a < 0.125 && b < 0.375 => mul([130.0, 255.0, 160.0], glow),
                _ if b > 0.5 - px => [70.0, 140.0, 98.0],
                _ => [28.0, 62.0, 46.0],
            }
        }
        Tile::PortalA | Tile::PortalB | Tile::PortalC => {
            let col = match t {
                Tile::PortalA => [225.0, 90.0, 245.0],
                Tile::PortalB => [80.0, 220.0, 235.0],
                _ => [250.0, 190.0, 70.0],
            };
            let swirl = (dy.atan2(dx) * 2.0 + d * 14.0 - time * 2.2).sin();
            match d {
                d if d < 0.12 => [255.0; 3],
                d if d > 0.49 => mul(ground, 0.7),
                d if d > 0.38 => mix(col, [255.0; 3], 0.25),
                _ if swirl > 0.0 => mul(col, 0.8),
                _ => mul(col, 0.3),
            }
        }
        // Доски поперёк, между ними щели.
        Tile::Bridge if (u * 4.0).fract() / 4.0 < px * 0.9 && side >= 8 => [78.0, 54.0, 34.0],
        Tile::Bridge => mul([158.0, 115.0, 70.0], 0.88 + 0.2 * rnd((x * 4.0) as i32, ty)),
        Tile::Tunnel if d < 0.14 => [206.0, 188.0, 124.0],
        Tile::Tunnel => [82.0, 77.0, 103.0],
    };
    if t != Tile::Ramp {
        c = height(map, (tx, ty), (u, w), px, t, c);
    }
    shadow(map, (tx, ty), (fu, fw), px, t, c)
}

/// Высота светлее, край её подчёркнут, а под обрывом лежит тень.
fn height(map: &MapData, (tx, ty): (i32, i32), (u, w): (f32, f32), px: f32, t: Tile, c: V) -> V {
    let drop = |ox: i32, oy: i32| {
        let (x, y) = (tx + ox, ty + oy);
        let inside = (0..map.w as i32).contains(&x) && (0..map.h as i32).contains(&y);
        inside && map.cliff((tx, ty), (x, y))
    };
    if !map.high(tx, ty) && !t.is_span() {
        let shaded = (drop(0, -1) && w < 0.3) || (drop(-1, 0) && u < 0.15);
        return if shaded { mul(c, 0.5) } else { c };
    }
    let c = match t {
        Tile::Floor => mix(c, [122.0, 114.0, 150.0], 0.5),
        Tile::Bridge | Tile::Tunnel => c,
        _ => mix(c, [255.0; 3], 0.08),
    };
    let mut gap: f32 = 1.0;
    for (ox, oy, g) in [(-1, 0, u), (1, 0, 1.0 - u), (0, -1, w), (0, 1, 1.0 - w)] {
        if drop(ox, oy) {
            gap = gap.min(g);
        }
    }
    let rim = match t {
        Tile::Tunnel => [10.0, 10.0, 15.0],
        Tile::Bridge => [214.0, 176.0, 118.0],
        _ => [172.0, 164.0, 202.0],
    };
    let wide = if t == Tile::Tunnel { 3.0 * px } else { px };
    if gap < wide {
        rim
    } else {
        c
    }
}

/// Тени стен (свет слева сверху) и объём самих стен.
fn shadow(map: &MapData, (tx, ty): (i32, i32), (u, w): (f32, f32), px: f32, t: Tile, c: V) -> V {
    let wall = |ox: i32, oy: i32| {
        let (x, y) = (tx + ox, ty + oy);
        x >= 0 && y >= 0 && map.tile(x, y).blocks_sight() && map.high(x, y) == map.high(tx, ty)
    };
    if t.blocks_sight() {
        // Нижняя грань сплошной стены темнее: видно, что она стоит.
        return if t != Tile::Steel && !wall(0, 1) && 1.0 - w < px { mul(c, 0.6) } else { c };
    }
    if t.is_span() {
        return c;
    }
    // Тень косая: угловая стена продолжает её, чтобы не было ступенек.
    let above = wall(0, -1) && w < 0.38 && (wall(-1, -1) || u > w * 0.6);
    let left = wall(-1, 0) && u < 0.25 && (wall(-1, -1) || w > u);
    let corner = wall(-1, -1) && u < 0.25 && w < 0.38;
    if above || left || corner {
        mul(c, 0.5)
    } else {
        c
    }
}
