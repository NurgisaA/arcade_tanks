//! Туман войны: какие клетки танк видит сейчас. Врагов в тумане сервер и не
//! присылает — здесь только картинка, поэтому подделывать её бесполезно.

use protocol::motion::Ground;
use protocol::sight::{middle, Eye, Post};
use protocol::{MapData, Snapshot, TANK, TILE};

/// Свет меняется плавно: за столько секунд от полной тьмы до полного.
const FADE: f32 = 0.18;

/// Глаза всей команды и её посты. `own` — взгляд самого игрока.
pub fn team_eyes(map: &MapData, snap: &Snapshot, own: Eye) -> (Vec<Eye>, Vec<Post>) {
    let (mut eyes, you) = (vec![own], &snap.you);
    if !you.shared {
        return (eyes, vec![]);
    }
    for t in snap.tanks.iter().filter(|t| t.team == you.team) {
        // Чужой взгляд — по середине клетки: пересчитывать реже, а на глаз не отличить.
        let at = middle(((t.x as i32 + TANK / 2).div_euclid(TILE), (t.y as i32 + TANK / 2).div_euclid(TILE)));
        eyes.push(Eye { at, up: t.up, dir: t.dir, range: Eye::range(map, at, t.class.stats().view) });
    }
    (eyes, Post::of(you.team, &snap.flags, &snap.points).collect())
}

#[derive(Default)]
pub struct Fog {
    w: usize,
    light: Vec<f32>,
    target: Vec<bool>,
    /// Для каких взглядов посчитано и какие клетки они видят.
    seen: Vec<(Eye, Vec<usize>)>,
    posts: Vec<Post>,
}

impl Fog {
    /// Карта изменилась: посчитать заново.
    pub fn stale(&mut self) {
        self.seen.clear();
    }

    fn cells(map: &MapData, eye: &Eye) -> Vec<usize> {
        let r = eye.range / TILE + 1;
        let (cx, cy) = (eye.at.0.div_euclid(TILE), eye.at.1.div_euclid(TILE));
        let (w, h) = (map.w as i32, map.h as i32);
        ((cy - r).max(0)..=(cy + r).min(h - 1))
            .flat_map(|y| ((cx - r).max(0)..=(cx + r).min(w - 1)).map(move |x| (x, y)))
            .filter(|c| eye.sees_any(map, middle(*c)))
            .map(|(x, y)| (y * w + x) as usize)
            .collect()
    }

    pub fn update(&mut self, map: &MapData, eyes: &[Eye], posts: &[Post], dt: f32) {
        let n = map.tiles.len();
        if self.light.len() != n || self.w != map.w as usize {
            *self =
                Self { w: map.w as usize, light: vec![0.0; n], target: vec![false; n], ..Default::default() };
        }
        if !self.seen.iter().map(|s| &s.0).eq(eyes) || self.posts != posts {
            // Кто не сдвинулся, того не пересчитываем.
            let mut old = std::mem::take(&mut self.seen);
            for eye in eyes {
                let same = old.iter().position(|s| s.0 == *eye);
                self.seen.push(same.map_or_else(|| (*eye, Self::cells(map, eye)), |k| old.swap_remove(k)));
            }
            self.posts = posts.to_vec();
            self.target.fill(false);
            self.seen.iter().flat_map(|s| &s.1).for_each(|i| self.target[*i] = true);
            for (i, lit) in self.target.iter_mut().enumerate().filter(|_| !posts.is_empty()) {
                *lit |= posts.iter().any(|p| p.covers(middle(((i % self.w) as i32, (i / self.w) as i32))));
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
        (0..20).for_each(|_| fog.update(&map, &[eye(Dir::Right)], &[], 0.02));
        assert_eq!((fog.light(23, 10), fog.light(24, 10), fog.light(27, 10)), (1.0, 1.0, 0.0));
        assert_eq!((fog.light(30, 13), fog.light(8, 10)), (1.0, 0.0));
        fog.update(&map, &[eye(Dir::Left)], &[], 0.02);
        assert!(fog.light(30, 13) < 1.0 && fog.light(30, 13) > 0.5, "гаснет плавно");
        (0..20).for_each(|_| fog.update(&map, &[eye(Dir::Left)], &[], 0.02));
        assert_eq!((fog.light(30, 13), fog.light(8, 10)), (0.0, 1.0));
        assert_eq!((fog.light(-1, 0), fog.light(40, 0), fog.light(0, 99)), (0.0, 0.0, 0.0));
        // Общий обзор: товарищ видит своё, пост — круг даже за стеной.
        let far = Eye { at: middle((8, 10)), ..eye(Dir::Left) };
        let post = Post { at: middle((35, 15)), radius: 10 };
        (0..20).for_each(|_| fog.update(&map, &[eye(Dir::Right), far], &[post], 0.02));
        assert_eq!(
            (fog.light(30, 13), fog.light(5, 10), fog.light(35, 17), fog.light(35, 18)),
            (1.0, 1.0, 1.0, 0.0)
        );
    }
}
