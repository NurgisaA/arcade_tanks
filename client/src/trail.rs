//! Следы на земле: колеи гусениц и гарь от взрывов. Только картинка: сюда
//! попадает лишь то, что игрок и так видел.

use protocol::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const TRACK: (f32, Duration) = (0.28, Duration::from_secs(5));
const SCORCH: (f32, Duration) = (0.75, Duration::from_secs(12));
const SCORCH_RADIUS: i32 = 6;

struct Mark {
    born: Instant,
    life: Duration,
    depth: f32,
}

impl Mark {
    /// Насколько след темнит землю сейчас, от 0 до 1.
    fn dark(&self, now: Instant) -> f32 {
        let age = now.saturating_duration_since(self.born).as_secs_f32();
        self.depth * (1.0 - age / self.life.as_secs_f32()).max(0.0)
    }
}

/// Ключ — пиксель мира.
#[derive(Default)]
pub struct Trail(HashMap<(i32, i32), Mark>);

impl Trail {
    pub fn update(&mut self, now: Instant, tanks: &[TankView], fx: &[Fx]) {
        self.0.retain(|_, m| m.dark(now) > 0.0);
        for t in tanks {
            // Только под кормой: перед танком следов ещё нет. Три пикселя
            // в длину, чтобы колея не рвалась на редких кадрах.
            for k in 0..3 {
                for side in [0, TANK - 1] {
                    let (x, y) = match t.dir {
                        Dir::Up => (side, TANK - 1 - k),
                        Dir::Down => (side, k),
                        Dir::Left => (TANK - 1 - k, side),
                        Dir::Right => (k, side),
                    };
                    self.mark(now, (t.x as i32 + x, t.y as i32 + y), TRACK);
                }
            }
        }
        for f in fx.iter().filter(|f| f.kind == FxKind::Explosion) {
            for dy in -SCORCH_RADIUS..=SCORCH_RADIUS {
                for dx in -SCORCH_RADIUS..=SCORCH_RADIUS {
                    let far = ((dx * dx + dy * dy) as f32).sqrt() / SCORCH_RADIUS as f32;
                    if far < 1.0 {
                        let at = (f.x as i32 + dx, f.y as i32 + dy);
                        self.mark(now, at, (SCORCH.0 * (1.0 - far * far), SCORCH.1));
                    }
                }
            }
        }
    }

    /// Слабый след не стирает сильный: колея не светлеет на гари.
    fn mark(&mut self, now: Instant, at: (i32, i32), (depth, life): (f32, Duration)) {
        if self.0.get(&at).is_none_or(|m| m.dark(now) <= depth) {
            self.0.insert(at, Mark { born: now, life, depth });
        }
    }

    pub fn iter(&self, now: Instant) -> impl Iterator<Item = ((i32, i32), f32)> + '_ {
        self.0.iter().map(move |(at, m)| (*at, m.dark(now)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_stay_behind_and_fade() {
        let start = Instant::now();
        let tank = |x| TankView {
            id: 1,
            x,
            y: 20,
            dir: Dir::Right,
            up: false,
            team: Team::Solo,
            class: Class::Medium,
            pivot: None,
            ghost: false,
            hp: 4,
            shield: false,
            idle: IDLE,
            protected: false,
        };
        let mut trail = Trail::default();
        for x in 10..30 {
            trail.update(start, &[tank(x)], &[]);
        }
        let dark = |trail: &Trail, at, now| trail.iter(now).find(|(p, _)| *p == at).map_or(0.0, |(_, d)| d);
        for x in 10..30 {
            assert_eq!(dark(&trail, (x, 20), start), TRACK.0);
            assert_eq!(dark(&trail, (x, 24), start), TRACK.0);
            assert_eq!(dark(&trail, (x, 22), start), 0.0, "между гусеницами чисто");
        }
        assert_eq!(dark(&trail, (33, 20), start), 0.0, "перед танком чисто");

        trail.update(start, &[], &[Fx { kind: FxKind::Explosion, x: 15, y: 20 }]);
        trail.update(start, &[tank(15)], &[]);
        assert_eq!(dark(&trail, (15, 20), start), SCORCH.0, "колея не стирает гарь");
        assert!(dark(&trail, (15, 20), start + SCORCH.1 / 2) < SCORCH.0);
        trail.update(start + SCORCH.1, &[], &[]);
        assert!(trail.0.is_empty());
    }
}
