//! Туман войны: какие клетки танк видит сейчас. Врагов в тумане сервер и не
//! присылает — здесь только картинка, поэтому подделывать её бесполезно.

use protocol::motion::Ground;
use protocol::sight::{middle, Eye};
use protocol::{MapData, TILE};

/// Свет меняется плавно: за столько секунд от полной тьмы до полного.
const FADE: f32 = 0.18;

#[derive(Default)]
pub struct Fog {
    w: usize,
    light: Vec<f32>,
    target: Vec<bool>,
    /// Для какого взгляда посчитано.
    last: Option<Eye>,
}

impl Fog {
    /// Карта изменилась: посчитать заново.
    pub fn stale(&mut self) {
        self.last = None;
    }

    pub fn update(&mut self, map: &MapData, eye: Eye, dt: f32) {
        let n = map.tiles.len();
        if self.light.len() != n || self.w != map.w as usize {
            *self = Self { w: map.w as usize, light: vec![0.0; n], target: vec![false; n], last: None };
        }
        if self.last != Some(eye) {
            self.last = Some(eye);
            self.target.fill(false);
            let r = eye.range / TILE + 1;
            let (cx, cy) = (eye.at.0.div_euclid(TILE), eye.at.1.div_euclid(TILE));
            for y in (cy - r).max(0)..=(cy + r).min(map.h as i32 - 1) {
                for x in (cx - r).max(0)..=(cx + r).min(map.w as i32 - 1) {
                    self.target[y as usize * self.w + x as usize] = eye.sees_any(map, middle((x, y)));
                }
            }
        }
        let step = dt / FADE;
        for (l, t) in self.light.iter_mut().zip(&self.target) {
            *l = if *t { (*l + step).min(1.0) } else { (*l - step).max(0.0) };
        }
    }

    /// Освещённость клетки от 0 до 1.
    pub fn light(&self, x: i32, y: i32) -> f32 {
        if x < 0 || y < 0 || x as usize >= self.w {
            return 0.0;
        }
        self.light.get(y as usize * self.w + x as usize).copied().unwrap_or(0.0)
    }
}

/// Скрыт ли танк под мостом или в туннеле.
pub fn under_span(map: &MapData, (x, y): (i32, i32), up: bool) -> bool {
    !up && map.tile(x, y).is_span()
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{Dir, Tile};

    #[test]
    fn light_follows_the_gaze() {
        let mut tiles = vec![Tile::Floor; 40 * 20];
        tiles[10 * 40 + 24] = Tile::Steel;
        let map = MapData { w: 40, h: 20, tiles, ..Default::default() };
        let eye = |dir| Eye { at: middle((20, 10)), up: false, dir, range: 70 };
        let mut fog = Fog::default();
        (0..20).for_each(|_| fog.update(&map, eye(Dir::Right), 0.02));
        assert_eq!((fog.light(23, 10), fog.light(24, 10), fog.light(27, 10)), (1.0, 1.0, 0.0));
        assert_eq!((fog.light(30, 13), fog.light(8, 10)), (1.0, 0.0));
        fog.update(&map, eye(Dir::Left), 0.02);
        assert!(fog.light(30, 13) < 1.0 && fog.light(30, 13) > 0.5, "гаснет плавно");
        (0..20).for_each(|_| fog.update(&map, eye(Dir::Left), 0.02));
        assert_eq!((fog.light(30, 13), fog.light(8, 10)), (0.0, 1.0));
        assert_eq!((fog.light(-1, 0), fog.light(40, 0), fog.light(0, 99)), (0.0, 0.0, 0.0));
    }
}
