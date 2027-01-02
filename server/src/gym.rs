//! Среда для обучения нейробота: много матчей сразу, без сети и отрисовки.
//! Собирается только с признаком `gym`, в обычный сервер не попадает.

use super::neural::{Act, EVERY, FACTS, GRID};
use super::*;
use crate::record::Recorder;

#[path = "lessons.rs"]
mod lessons;
pub use lessons::Lesson;
use lessons::Task;

/// Настройки матча.
#[derive(Clone, Debug)]
pub struct Setup {
    pub mode: Mode,
    pub tanks: usize,
    /// Сколько из них учатся: в командах — первые у красных.
    pub learners: usize,
    /// Обучаемые поровну в обеих командах (игра с собой).
    pub split: bool,
    /// Сложность остальных ботов; `None` — любая.
    pub skill: Option<Skill>,
    /// Обучаемыми управляют обычные боты, а мы смотрим и запоминаем.
    pub teacher: bool,
    /// Сколько секунд длится матч (кроме королевской битвы).
    pub secs: u32,
    /// Доля матчей на готовых картах, в процентах.
    pub authored: u32,
    pub size: Size,
    /// Ставить ли случайные метки.
    pub calls: bool,
    /// Урок вместо обычного матча.
    pub lesson: Option<Lesson>,
}

/// Что случилось с танком за шаг; веса наград назначает обучение.
pub const GAINS: usize = 19;
pub const GAIN_NAMES: [&str; GAINS] = [
    "kill", "death", "dealt", "taken", "pickup", "build", "score", "lost", "capture", "flag", "back",
    "point", "win", "loss", "approach", "shot", "answer", "heal", "spin",
];

#[derive(Clone, Copy, Default)]
struct Before {
    kills: u16,
    deaths: u16,
    tally: Tally,
    captures: u16,
    score: [u16; 2],
    goal: Option<((i32, i32), i32)>,
    /// Едет по метке.
    called: bool,
}

pub struct Arena {
    setup: Setup,
    maps: Arc<Vec<MapData>>,
    game: Game,
    ids: Vec<u32>,
    task: Task,
    rng: StdRng,
    demo: Option<Recorder>,
    /// Законченная запись последнего матча.
    pub ready: Option<Vec<u8>>,
    record: bool,
}

/// Место для наблюдений одного танка.
pub struct Slot<'a> {
    pub grid: &'a mut [u8],
    pub facts: &'a mut [f32],
    pub gains: &'a mut [f32],
    /// 0 — продолжает, 1 — погиб, 2 — матч окончен.
    pub done: &'a mut u8,
    pub alive: &'a mut u8,
    /// Что сделал учитель за этот шаг.
    pub label: &'a mut [u8],
}

impl Arena {
    pub fn new(setup: Setup, maps: Arc<Vec<MapData>>, seed: u64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let (game, task) = Self::start(&setup, &maps, &mut rng);
        let ids = Self::learners(&setup, &game);
        Self { setup, maps, game, ids, task, rng, demo: None, ready: None, record: false }
    }

    pub fn configure(&mut self, setup: Setup) {
        self.setup = setup;
        self.restart();
    }

    pub fn record(&mut self, on: bool) {
        (self.record, self.ready) = (on, None);
        self.restart();
    }

    fn learners(setup: &Setup, g: &Game) -> Vec<u32> {
        let mut ids: Vec<u32> = g.tanks.iter().map(|t| t.id).collect();
        if !setup.split {
            ids.sort_by_key(|id| g.team(*id) == Team::Blue);
        }
        ids.truncate(setup.learners);
        ids
    }

    fn start(s: &Setup, maps: &[MapData], rng: &mut StdRng) -> (Game, Task) {
        let fits = |m: &&MapData| match s.mode {
            Mode::Ctf => m.bases.is_some(),
            Mode::Royale => m.w >= 60,
            Mode::Control => !m.points_or_auto().is_empty(),
            // В дуэли на огромной карте соперники не встретятся.
            _ => s.tanks > 4 || m.w <= 64,
        };
        let list: Vec<&MapData> = maps.iter().filter(fits).collect();
        let source = match list.choose(rng) {
            Some(m) if rng.gen_range(0..100) < s.authored => MapSource::Fixed((*m).clone()),
            _ => MapSource::Random(s.size),
        };
        let skill = s.skill.unwrap_or_else(|| Skill::ALL[rng.gen_range(0..3)]);
        let mut g = Game::new(s.mode, s.tanks as u8, source, rng.gen()).with_skill(skill);
        for id in Self::learners(s, &g) {
            // Механик один почти не воин: ему нужны товарищи.
            let kinds = if s.mode.has_teams() && s.tanks > 2 { 4 } else { 3 };
            let class = Class::ALL[rng.gen_range(0..kinds)];
            let i = g.index_of(id).unwrap();
            let t = &mut g.tanks[i];
            if !s.teacher {
                (t.class, t.next_class) = (class, class);
                t.name =
                    format!("Нейрон{}", if s.learners > 1 { (i + 1).to_string() } else { String::new() });
            }
            let brain = t.bot.as_mut().unwrap();
            brain.mind = Some(Box::default());
            brain.watched = s.teacher;
        }
        g.reset_round();
        g.phase = Phase::Playing;
        g.timer = if s.mode == Mode::Royale { g.round_ticks() } else { s.secs * SEC };
        g.events.clear();
        g.events.push(Event::RoundStart);
        let task = s.lesson.map_or_else(Task::default, |l| g.lesson(l, Self::learners(s, &g)[0], rng));
        (g, task)
    }

    fn restart(&mut self) {
        (self.game, self.task) = Self::start(&self.setup, &self.maps, &mut self.rng);
        self.ids = Self::learners(&self.setup, &self.game);
        self.demo = None;
        if self.record {
            self.demo = Some(Recorder::default());
            self.film();
        }
    }

    fn film(&mut self) {
        let g = &mut self.game;
        let (events, tiles) = (std::mem::take(&mut g.events), std::mem::take(&mut g.changed_tiles));
        let Some(demo) = &mut self.demo else { return };
        let mut news = vec![];
        if !tiles.is_empty() {
            news.push(ServerMsg::Tiles(tiles));
        }
        if std::mem::take(&mut g.roster_dirty) {
            news.push(ServerMsg::Roster(g.roster()));
        }
        news.extend(events.iter().filter_map(|e| g.feed(e)).map(ServerMsg::Feed));
        demo.frame(g, news);
    }

    fn before(&self, id: u32) -> Before {
        let Some(i) = self.game.index_of(id) else { return Before::default() };
        let t = &self.game.tanks[i];
        let goal = t.alive.then(|| self.game.main_goal(i)).flatten();
        Before {
            kills: t.kills,
            deaths: t.deaths,
            tally: t.tally,
            captures: t.captures,
            score: self.game.score,
            goal: goal.map(|g| (g, distance(t.center(), g))),
            called: t.bot.as_ref().is_some_and(|b| b.mind.as_ref().is_some_and(|m| m.call.is_some())),
        }
    }

    pub fn look(&mut self, slots: &mut [Slot]) {
        for (id, s) in self.ids.iter().zip(slots) {
            let Some(i) = self.game.index_of(*id) else { continue };
            *s.alive = self.game.tanks[i].alive as u8;
            if *s.alive == 0 {
                s.grid.fill(0);
                s.facts.fill(0.0);
                continue;
            }
            let Some(mut brain) = self.game.tanks[i].bot.take() else { continue };
            let order = match self.task.goal {
                Some(goal) => (Some(goal), None),
                None if brain.watched => Default::default(),
                None => self.game.order(i, &mut brain),
            };
            let mut mind = brain.mind.take().unwrap_or_default();
            mind.listen(order);
            let goal = brain.watched.then_some(brain.goal()).flatten();
            self.game.observe(i, &mut mind, goal, s.grid, s.facts);
            brain.mind = Some(mind);
            self.game.tanks[i].bot = Some(brain);
        }
    }

    /// Метки ставят люди, а в обучении — случайный танк: сеть должна привыкнуть
    /// их слушать. В среднем раз в 12 секунд на матч.
    fn random_call(&mut self) {
        if !self.setup.calls || !self.game.mode.has_teams() || !self.rng.gen_ratio(1, 12 * SEC / EVERY) {
            return;
        }
        let call = *TeamCall::ALL.choose(&mut self.rng).unwrap();
        if let Some(id) = self.game.tanks.choose(&mut self.rng).map(|t| t.id) {
            self.game.call(id, call);
        }
    }

    /// Один шаг обучения: решения, `EVERY` тактов игры и новые наблюдения.
    pub fn step(&mut self, acts: &[Act], slots: &mut [Slot]) {
        let before: Vec<Before> = self.ids.iter().map(|id| self.before(*id)).collect();
        for (id, act) in self.ids.iter().zip(acts) {
            let Some(i) = self.game.index_of(*id) else { continue };
            let t = &mut self.game.tanks[i];
            t.done = Act::default();
            if let Some(m) = t.bot.as_mut().filter(|b| !b.watched).and_then(|b| b.mind.as_mut()) {
                m.act = *act;
                t.kit.asked = act.build;
            }
        }
        self.random_call();
        let (mut winners, mut over) = (vec![], false);
        let mut taken = vec![];
        for k in 0..EVERY {
            self.game.step();
            for id in &self.ids {
                let Some(i) = self.game.index_of(*id) else { continue };
                let t = &mut self.game.tanks[i];
                if k == 0 {
                    t.done.go = Act::from_dir(t.want);
                }
                t.done.fire |= t.fire;
                t.done.build |= t.kit.site.is_some_and(|s| s.1 + EVERY >= fort::BUILD);
            }
            for e in &self.game.events {
                match e {
                    Event::RoundEnd { winners: w, .. } => (winners, over) = (w.clone(), true),
                    Event::FlagTaken { by, .. } => taken.push((*by, 9)),
                    Event::PointTaken { by, .. } => taken.push((*by, 11)),
                    _ => {}
                }
            }
            if self.setup.lesson.is_some() {
                if let Some(w) = self.game.lesson_end(&self.task, self.ids[0]) {
                    (winners, over) = (w, true);
                }
            }
            self.film();
            if over {
                break;
            }
        }
        for ((id, b), s) in self.ids.iter().zip(&before).zip(slots.iter_mut()) {
            s.gains.fill(0.0);
            let answered = self.game.arrived(*id) && b.called;
            let Some(i) = self.game.index_of(*id) else { continue };
            let t = &self.game.tanks[i];
            let own = t.team.index().unwrap_or(0);
            let died = t.deaths > b.deaths;
            let won = winners.contains(id);
            let d = |a: u16, b: u16| a.saturating_sub(b) as f32;
            let score = |k: usize| d(self.game.score[k], b.score[k]);
            let closer = match (b.goal, t.alive) {
                (Some((g, far)), true) => {
                    ((far - distance(t.center(), g)) as f32 / TILE as f32).clamp(-2.0, 2.0)
                }
                _ => 0.0,
            };
            let count = |k: usize| taken.iter().filter(|x| **x == (*id, k)).count() as f32;
            let gains = [
                d(t.kills, b.kills),
                died as u8 as f32,
                d(t.tally.dealt, b.tally.dealt) / UNIT as f32,
                d(t.tally.taken, b.tally.taken) / UNIT as f32,
                d(t.tally.picked, b.tally.picked),
                t.done.build as u8 as f32,
                score(own),
                score(1 - own),
                d(t.captures, b.captures),
                count(9),
                d(t.tally.returned, b.tally.returned),
                count(11),
                won as u8 as f32,
                (over && !won && !winners.is_empty()) as u8 as f32,
                closer,
                d(t.tally.shots, b.tally.shots) * (t.class.stats().damage.min(UNIT) as f32 / UNIT as f32),
                answered as u8 as f32,
                d(t.tally.healed, b.tally.healed) / UNIT as f32,
                d(t.tally.spun, b.tally.spun),
            ];
            s.gains.copy_from_slice(&gains);
            *s.done = if over { 2 } else { died as u8 };
            s.label.copy_from_slice(&[t.done.go, t.done.fire as u8, t.done.build as u8]);
            if self.setup.lesson.is_some() {
                s.label[0] = self.task.answer;
            }
        }
        if over {
            let report = self.game.report().unwrap_or_default();
            self.ready = self.demo.take().and_then(|d| d.finish(&self.game, report));
            self.restart();
        }
        self.look(slots);
    }
}

fn distance(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

pub const SIZES: (usize, usize) = (GRID, FACTS);
