//! Плавное движение при любой задержке сети.
//!
//! * Свой танк клиент двигает сразу, по тем же правилам, что и сервер
//!   (`protocol::motion`), а по каждому снимку сверяется: берёт положение от
//!   сервера и повторяет поверх него ещё не учтённые такты. Решает сервер:
//!   если он не согласен, танк плавно возвращается куда надо.
//! * Остальные танки и снаряды показываются с небольшим запаздыванием, между
//!   двумя снимками. Запас подстраивается под неровность сети.
//!
//! Время передаётся снаружи в секундах, поэтому всё проверяется тестами.

use protocol::motion::Ground;
use protocol::*;
use std::collections::{HashMap, VecDeque};

const TICK: f64 = 1.0 / TICK_RATE as f64;
/// По стольким последним снимкам оцениваем сеть.
const LAG_WINDOW: usize = 90;
const MAX_JITTER: f64 = 0.15;
/// Расхождение больше этого не сглаживаем: это появление на новом месте.
const SNAP_DISTANCE: f32 = 8.0;
const MAX_REPLAY: usize = 45;

pub type Pos = (f32, f32);

/// Готовый к отрисовке кадр.
pub struct Frame {
    pub snap: Snapshot,
    /// Точные (дробные) положения танков.
    pub tanks: HashMap<u32, Pos>,
    /// Левый верхний угол танка, за которым следит камера.
    pub cam: Pos,
}

#[derive(Clone, Copy)]
struct Body {
    x: i32,
    y: i32,
    acc: i32,
    dir: Dir,
    up: bool,
    pivot: Pivot,
}

pub struct Smooth {
    me: u32,
    snaps: VecDeque<Snapshot>,
    lags: VecDeque<f64>,
    delay: f64,
    playhead: f64,
    last: f64,

    // Предсказание своего танка.
    body: Option<Body>,
    held: Option<Dir>,
    turn: Option<Dir>,
    /// Такты, которые сервер ещё не подтвердил, и номер первого из них.
    steps: VecDeque<Option<Dir>>,
    first_step: u64,
    /// С какого такта действует каждое намерение.
    starts: VecDeque<(u32, u64)>,
    clock: f64,
    /// Ещё не сглаженная поправка.
    offset: Pos,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn time_of(s: &Snapshot) -> f64 {
    s.tick as f64 * TICK
}

impl Smooth {
    pub fn new(me: u32, now: f64) -> Self {
        Self {
            me,
            snaps: VecDeque::new(),
            lags: VecDeque::new(),
            delay: TICK,
            playhead: f64::MIN,
            last: now,
            body: None,
            held: None,
            turn: None,
            steps: VecDeque::new(),
            first_step: 0,
            starts: VecDeque::from([(0, 0)]),
            clock: now,
            offset: (0.0, 0.0),
        }
    }

    // ------------------------------------------------------------ свой танк

    /// Игрок сменил намерение; `seq` уходит на сервер вместе с ним.
    pub fn input(&mut self, now: f64, map: &MapData, seq: u32, dir: Option<Dir>) {
        self.run_ticks(now, map);
        let before = self.own(now, map);
        self.held = dir;
        self.turn = dir.or(self.turn);
        self.starts.push_back((seq, self.first_step + self.steps.len() as u64));
        self.absorb(before, now, map);
    }

    /// Сдвиг предсказания не должен быть виден рывком: копим его в `offset`.
    fn absorb(&mut self, before: Option<Pos>, now: f64, map: &MapData) {
        let (Some(a), Some(b)) = (before, self.own(now, map)) else {
            self.offset = (0.0, 0.0);
            return;
        };
        let d = (a.0 - b.0 + self.offset.0, a.1 - b.1 + self.offset.1);
        self.offset = if d.0.abs().max(d.1.abs()) <= SNAP_DISTANCE { d } else { (0.0, 0.0) };
    }

    fn slow_turn(&self) -> bool {
        self.snaps.back().is_some_and(|s| s.you.slow_turn)
    }

    fn speed(&self, at: (i32, i32), map: &MapData) -> i32 {
        let Some(s) = self.snaps.back() else { return 0 };
        if s.you.site.is_some() || s.paused > 0 {
            return 0; // во время стройки и на паузе танк стоит
        }
        let boosted = s.you.effects.iter().any(|(k, _)| *k == PickupKind::Speed);
        let carrying = s.flags.iter().any(|f| f.carrier == Some(self.me));
        motion::speed(s.you.class, boosted, carrying, map.under(at))
    }

    fn advance(&self, at: ((i32, i32), bool), d: Dir, map: &MapData) -> ((i32, i32), bool) {
        let tanks = self.snaps.back().map_or(&[][..], |s| &s.tanks);
        let others = tanks.iter().filter(|t| t.id != self.me).map(|t| ((t.x as i32, t.y as i32), t.up));
        motion::advance(map, at, d, others)
    }

    fn step(&self, mut b: Body, dir: Option<Dir>, map: &MapData) -> Body {
        // Во время стройки и на паузе танк не слушается.
        if self.snaps.back().is_some_and(|s| s.you.site.is_some() || s.paused > 0) {
            return b;
        }
        if let Some(d) = motion::steer(&mut b.dir, &mut b.pivot, dir, self.slow_turn()) {
            b.acc += self.speed((b.x, b.y), map);
            while b.acc >= motion::SUBPIXEL {
                b.acc -= motion::SUBPIXEL;
                ((b.x, b.y), b.up) = self.advance(((b.x, b.y), b.up), d, map);
            }
        }
        b
    }

    fn run_ticks(&mut self, now: f64, map: &MapData) {
        if now - self.clock > 0.3 {
            self.clock = now - TICK; // клиент «спал» — не навёрстываем
        }
        while now - self.clock >= TICK {
            self.clock += TICK;
            let dir = self.held.or(self.turn);
            self.turn = None;
            self.steps.push_back(dir);
            if self.steps.len() > MAX_REPLAY {
                self.steps.pop_front();
                self.first_step += 1;
            }
            self.body = self.body.map(|b| self.step(b, dir, map));
        }
    }

    /// Предсказанное положение с точностью до доли пикселя, без поправки.
    fn own(&self, now: f64, map: &MapData) -> Option<Pos> {
        let b = self.body?;
        let (mut p, mut up) = ((b.x, b.y), b.up);
        // Пока танк поворачивается, он стоит.
        let ahead = |d: &Dir| !self.slow_turn() || *d == b.dir;
        let Some(d) = self.held.filter(ahead) else { return Some((p.0 as f32, p.1 as f32)) };
        let phase = ((now - self.clock) / TICK).clamp(0.0, 1.0) as f32;
        let mut acc = b.acc as f32 + self.speed(p, map) as f32 * phase;
        let unit = motion::SUBPIXEL as f32;
        while acc >= unit {
            acc -= unit;
            (p, up) = self.advance((p, up), d, map);
        }
        let (next, _) = self.advance((p, up), d, map);
        let t = acc / unit;
        Some((lerp(p.0 as f32, next.0 as f32, t), lerp(p.1 as f32, next.1 as f32, t)))
    }

    // ------------------------------------------------------------ снимки

    pub fn snapshot(&mut self, now: f64, map: &MapData, ack: (u32, u32), snap: Snapshot) {
        self.run_ticks(now, map);
        let before = self.own(now, map);

        // Отбрасываем такты, которые сервер уже выполнил.
        while self.starts.len() > 1 && self.starts[0].0 != ack.0 && self.starts[1].0 <= ack.0 {
            self.starts.pop_front();
        }
        if ack.0 != 0 && self.starts[0].0 == ack.0 {
            let done = self.starts[0].1 + ack.1 as u64;
            while self.first_step < done && self.steps.pop_front().is_some() {
                self.first_step += 1;
            }
            if self.first_step < done {
                // Сервер насчитал больше тактов: подводим свой счётчик.
                self.first_step = done;
            }
        }

        let mine = snap.tanks.iter().find(|t| t.id == self.me);
        let frozen = matches!(snap.phase, Phase::Finished(_));
        let start = mine.filter(|_| snap.you.alive).map(|t| Body {
            x: t.x as i32,
            y: t.y as i32,
            up: t.up,
            acc: snap.you.acc,
            dir: t.dir,
            pivot: t.pivot,
        });

        self.lags.push_back(now - time_of(&snap));
        if self.lags.len() > LAG_WINDOW {
            self.lags.pop_front();
        }
        self.snaps.push_back(snap);
        while self.snaps.len() > 2 && time_of(&self.snaps[1]) <= self.playhead {
            self.snaps.pop_front();
        }
        if self.snaps.len() > 30 {
            self.snaps.pop_front();
        }

        self.body = start.map(|b| {
            let replay = self.steps.iter().filter(|_| !frozen);
            replay.fold(b, |b, dir| self.step(b, *dir, map))
        });
        self.absorb(before, now, map);
    }

    /// Собирает кадр на момент `now` и эффекты, до которых дошло время.
    pub fn frame(&mut self, now: f64, map: &MapData) -> Option<(Frame, Vec<Fx>)> {
        self.run_ticks(now, map);
        let dt = (now - self.last).clamp(0.0, 0.1);
        self.last = now;
        for v in [&mut self.offset.0, &mut self.offset.1] {
            let k = (dt as f32 * (12.0 + v.abs() * 6.0)).min(v.abs());
            *v -= k * v.signum();
        }
        let newest = self.snaps.back()?.clone();

        // Насколько поздно приходят снимки по сравнению с самыми быстрыми.
        let mut lags: Vec<f64> = self.lags.iter().copied().collect();
        lags.sort_by(f64::total_cmp);
        let fastest = lags[0];
        let slow = lags[(lags.len() - 1) * 95 / 100];
        let target = (slow - fastest).min(MAX_JITTER) + TICK;
        self.delay += (target - self.delay) * (dt * 3.0).min(1.0);
        let played = self.playhead;
        self.playhead = played.max(now - fastest - self.delay);

        let i = self.snaps.iter().rposition(|s| time_of(s) <= self.playhead).unwrap_or(0);
        let a = &self.snaps[i];
        let b = self.snaps.get(i + 1).unwrap_or(a);
        let span = time_of(b) - time_of(a);
        let t = if span > 0.0 { ((self.playhead - time_of(a)) / span).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let fx = self
            .snaps
            .iter()
            .filter(|s| time_of(s) > played && time_of(s) <= self.playhead)
            .flat_map(|s| s.fx.iter().copied())
            .collect();

        let near = |ax: i16, ay: i16, bx: i16, by: i16| (ax - bx).abs().max((ay - by).abs()) <= 8;
        let mut tanks = HashMap::new();
        let mut snap = Snapshot { tanks: vec![], ..a.clone() };
        for tank in a.tanks.iter().filter(|x| x.id != self.me) {
            let to =
                b.tanks.iter().find(|n| n.id == tank.id && near(tank.x, tank.y, n.x, n.y)).unwrap_or(tank);
            let p = (lerp(tank.x as f32, to.x as f32, t), lerp(tank.y as f32, to.y as f32, t));
            tanks.insert(tank.id, p);
            snap.tanks.push(TankView { x: p.0.round() as i16, y: p.1.round() as i16, ..tank.clone() });
        }
        for bullet in &mut snap.bullets {
            // Продолжение того же снаряда в следующем снимке: впереди по курсу.
            let (dx, dy) = bullet.dir.delta();
            let ahead = |n: &&BulletView| {
                let (x, y) = ((n.x - bullet.x) as i32, (n.y - bullet.y) as i32);
                let k = x * dx + y * dy;
                n.dir == bullet.dir
                    && n.team == bullet.team
                    && (1..=n.class.stats().bullet_speed.max(8)).contains(&k)
                    && (x, y) == (dx * k, dy * k)
            };
            let gap = |n: &&BulletView| (n.x - bullet.x).abs() + (n.y - bullet.y).abs();
            if let Some(n) = b.bullets.iter().filter(ahead).min_by_key(gap) {
                bullet.x = lerp(bullet.x as f32, n.x as f32, t).round() as i16;
                bullet.y = lerp(bullet.y as f32, n.y as f32, t).round() as i16;
            }
        }

        // Панели и свой танк — по самым свежим данным.
        let half = (TANK / 2) as f32;
        let mut cam = (newest.you.cam_x as f32 - half, newest.you.cam_y as f32 - half);
        if let (Some(p), Some(body)) = (self.own(now, map), self.body) {
            cam = (p.0 + self.offset.0, p.1 + self.offset.1);
            if let Some(mine) = newest.tanks.iter().find(|x| x.id == self.me) {
                let free = newest.you.site.is_none() && !newest.you.slow_turn;
                let dir = self.held.filter(|_| free).unwrap_or(body.dir);
                let (x, y) = (cam.0.round() as i16, cam.1.round() as i16);
                snap.tanks.push(TankView { x, y, dir, up: body.up, pivot: body.pivot, ..mine.clone() });
                tanks.insert(self.me, cam);
            }
        } else {
            let (from, to) = (&a.you, &b.you);
            // За чужим танком (в записи `me` — ноль) камера едет плавно.
            if (!from.alive || self.me == 0) && near(from.cam_x, from.cam_y, to.cam_x, to.cam_y) {
                let mid = |p: i16, q: i16| lerp(p as f32, q as f32, t) - half;
                cam = (mid(from.cam_x, to.cam_x), mid(from.cam_y, to.cam_y));
            }
        }
        for f in snap.flags.iter_mut().filter(|f| f.carrier == Some(self.me)) {
            (f.x, f.y) = ((cam.0 + half) as i16, (cam.1 + half) as i16);
        }
        snap.you = You { cam_x: (cam.0 + half) as i16, cam_y: (cam.1 + half) as i16, ..newest.you };
        snap.phase = newest.phase;
        snap.time_left = newest.time_left;
        snap.score = newest.score;
        snap.points = newest.points;
        snap.alive = newest.alive;
        Some((Frame { snap, tanks, cam }, fx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u32 = 1;

    fn map(wall: Option<usize>) -> MapData {
        let mut tiles = vec![Tile::Floor; 60 * 20];
        if let Some(x) = wall {
            (0..20).for_each(|y| tiles[y * 60 + x] = Tile::Steel);
        }
        MapData { name: "т".into(), w: 60, h: 20, tiles, ..Default::default() }
    }

    /// Мини-сервер с теми же правилами, что и настоящий.
    struct Host {
        body: Body,
        foe: i32,
        tick: u32,
        held: Option<Dir>,
        turn: Option<Dir>,
        ack: (u32, u32),
        slow: bool,
    }

    impl Host {
        fn step(&mut self, map: &MapData) -> ((u32, u32), Snapshot) {
            self.tick += 1;
            self.ack.1 += 1;
            self.foe += (self.tick % 2) as i32;
            let turn = self.turn.take();
            let want = self.held.or(turn);
            if let Some(d) = motion::steer(&mut self.body.dir, &mut self.body.pivot, want, self.slow) {
                self.body.acc +=
                    motion::speed(Class::Medium, false, false, map.under((self.body.x, self.body.y)));
                while self.body.acc >= 100 {
                    self.body.acc -= 100;
                    let at = ((self.body.x, self.body.y), self.body.up);
                    ((self.body.x, self.body.y), self.body.up) =
                        motion::advance(map, at, d, std::iter::empty());
                }
            }
            let tank = |id, x, y| TankView {
                id,
                x: x as i16,
                y: y as i16,
                dir: self.body.dir,
                up: false,
                team: Team::Solo,
                class: Class::Medium,
                pivot: self.body.pivot,
                ghost: false,
                hp: 4,
                shield: false,
                idle: IDLE,
                protected: false,
            };
            let you = You {
                team: Team::Solo,
                alive: true,
                hp: 4,
                shield: false,
                class: Class::Medium,
                next_class: Class::Medium,
                effects: vec![],
                respawn_s: None,
                acc: self.body.acc,
                blocks: 2,
                refill_s: None,
                gun: GunView::default(),
                site: None,
                cam_x: self.body.x as i16 + 2,
                cam_y: self.body.y as i16 + 2,
                cam_dir: self.body.dir,
                cam_up: false,
                view: 70,
                shared: false,
                slow_turn: self.slow,
            };
            let snap = Snapshot {
                tick: self.tick,
                phase: Phase::Playing,
                paused: 0,
                time_left: 9,
                score: [0; 2],
                alive: 2,
                you,
                tanks: vec![tank(ME, self.body.x, self.body.y), tank(2, self.foe, 80)],
                bullets: vec![],
                pickups: vec![],
                flags: vec![],
                points: vec![],
                zone: None,
                fx: vec![],
            };
            (self.ack, snap)
        }
    }

    /// Прогоняет сценарий через сеть с задержкой; возвращает кадры
    /// (время, свой x, чужой x) и конечное место на сервере.
    fn play(
        script: &[(f64, Option<Dir>)],
        wall: Option<usize>,
        delay: f64,
        jitter: f64,
        end: f64,
    ) -> (Vec<(f64, f32, f32)>, f32) {
        play_with(false, script, wall, delay, jitter, end)
    }

    fn play_with(
        slow: bool,
        script: &[(f64, Option<Dir>)],
        wall: Option<usize>,
        delay: f64,
        jitter: f64,
        end: f64,
    ) -> (Vec<(f64, f32, f32)>, f32) {
        let map = map(wall);
        let body = Body { x: 50, y: 50, acc: 0, up: false, dir: Dir::Up, pivot: None };
        let mut host = Host { slow, body, foe: 50, tick: 0, held: None, turn: None, ack: (0, 0) };
        let mut s = Smooth::new(ME, 0.0);
        let mut noise = 7u32;
        let mut late = |now: f64| {
            noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12345);
            now + delay + jitter * ((noise >> 16) % 1000) as f64 / 1000.0
        };
        let (mut up, mut down) = (VecDeque::new(), VecDeque::new());
        let (mut next_host, mut script, mut seq) = (0.011, script.iter().peekable(), 0);
        let mut frames = vec![];
        let mut ms = 0;
        while (ms as f64) < end * 1000.0 {
            let now = ms as f64 / 1000.0;
            if let Some((_, dir)) = script.next_if(|(t, _)| *t <= now) {
                seq += 1;
                s.input(now, &map, seq, *dir);
                let t = up.back().map_or(0.0, |(t, _, _)| *t);
                up.push_back((late(now).max(t), seq, *dir));
            }
            while up.front().is_some_and(|(t, _, _)| *t <= now) {
                let (_, n, dir) = up.pop_front().unwrap();
                (host.held, host.turn, host.ack) = (dir, dir.or(host.turn), (n, 0));
            }
            if now >= next_host {
                next_host += TICK;
                let t: f64 = down.back().map_or(0.0, |(t, _)| *t);
                let m = host.step(&map);
                down.push_back((late(now).max(t), m));
            }
            while down.front().is_some_and(|(t, _)| *t <= now) {
                let (_, (ack, snap)) = down.pop_front().unwrap();
                s.snapshot(now, &map, ack, snap);
            }
            if ms % 16 == 0 {
                if let Some((f, _)) = s.frame(now, &map) {
                    frames.push((now, f.tanks[&ME].0, f.tanks.get(&2).map_or(0.0, |p| p.0)));
                }
            }
            ms += 1;
        }
        (frames, host.body.x as f32)
    }

    const GO: &[(f64, Option<Dir>)] = &[(2.0, Some(Dir::Right)), (4.0, None)];
    const NETS: [(f64, f64); 4] = [(0.0, 0.0), (0.03, 0.01), (0.08, 0.04), (0.15, 0.08)];

    #[test]
    fn own_tank_reacts_at_once_and_agrees_with_server() {
        for (delay, jitter) in NETS {
            let (frames, server) = play(GO, None, delay, jitter, 6.0);
            let moved = frames.iter().find(|f| f.1 > 50.2).unwrap().0;
            assert!(moved - 2.0 < 0.04, "отклик {:.0} мс при задержке {delay}", (moved - 2.0) * 1000.0);
            let last = frames.last().unwrap().1;
            assert!((last - server).abs() < 0.01, "{last} и {server}");
        }
    }

    #[test]
    fn motion_is_even() {
        for (delay, jitter) in NETS {
            let (frames, _) = play(GO, None, delay, jitter, 6.0);
            let per_frame = Class::Medium.stats().speed as f32 / 100.0 * 30.0 * 0.016;
            for w in frames.windows(2).filter(|w| w[0].0 > 3.0 && w[1].0 < 3.95) {
                let own = w[1].1 - w[0].1;
                assert!((own - per_frame).abs() < 0.12, "свой шаг {own}, ждём {per_frame} ({delay})");
                let foe = w[1].2 - w[0].2;
                assert!((0.0..0.75).contains(&foe), "чужой шаг {foe} ({delay}, {jitter})");
            }
        }
    }

    #[test]
    fn walls_stop_prediction_too() {
        let (frames, server) = play(GO, Some(14), 0.1, 0.03, 6.0);
        assert_eq!(server, 65.0);
        assert!(frames.iter().all(|f| f.1 <= 65.01));
    }

    #[test]
    fn slow_turns_agree_with_server() {
        // Туда-сюда быстрее, чем танк успевает развернуться, потом прямо.
        let weave: Vec<_> = (0..20)
            .map(|i| (2.0 + i as f64 * 0.17, Some(if i % 2 == 0 { Dir::Left } else { Dir::Right })))
            .chain([(5.5, None)])
            .collect();
        for (delay, jitter) in NETS {
            let (frames, server) = play_with(true, &weave, None, delay, jitter, 7.0);
            assert!((frames.last().unwrap().1 - server).abs() < 0.01, "{delay}");
            for w in frames.windows(2) {
                assert!((w[1].1 - w[0].1).abs() < 1.2, "рывок при задержке {delay}");
            }
        }
    }

    #[test]
    fn short_taps_agree_with_server() {
        let taps: Vec<_> = (0..12)
            .flat_map(|i| {
                let (t, d) = (2.0 + i as f64 * 0.21, if i % 3 == 0 { Dir::Left } else { Dir::Right });
                [(t, Some(d)), (t + 0.007 * (i % 5) as f64, None)]
            })
            .collect();
        for (delay, jitter) in NETS {
            let (frames, server) = play(&taps, None, delay, jitter, 6.0);
            assert!((frames.last().unwrap().1 - server).abs() < 0.01);
        }
    }
}
