//! Симуляция матча. Чистая логика без сети: единственный источник истины.
//!
//! Извне приходят только [`Game::input`] (намерения игроков) и [`Game::step`]
//! (один такт). Скорость, перезарядка, попадания и счёт считаются здесь.

use crate::map::Map;
use protocol::motion::Ground;
use protocol::sight::{Eye, Flight, Post};
use protocol::*;
use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

// Дочерний модуль: ботам нужны внутренности симуляции, остальному серверу — нет.
#[path = "bots.rs"]
mod bots;
use bots::BotBrain;
#[path = "points.rs"]
mod points;
use points::ControlPoint;
#[path = "fort.rs"]
mod fort;
use fort::Kit;
#[path = "calls.rs"]
mod calls;
#[path = "gun.rs"]
mod gun;
use calls::Call;
#[cfg(feature = "gym")]
#[path = "gym.rs"]
pub mod gym;
#[path = "neural.rs"]
pub mod neural;
#[path = "squad.rs"]
mod squad;
#[path = "terrain.rs"]
mod terrain;

const SEC: u32 = TICK_RATE;
const BOT_ID: u32 = 1 << 31;

const PROTECTION: u32 = 2 * SEC;
const REVEAL: u32 = SEC;
/// Короткий обрыв связи флага не лишает, более долгий — лишает.
const ABANDONED: u32 = 5 * SEC;
/// Ближе этого расстояния танк в кустах всё-таки виден.
const BUSH_SPOT: i32 = 9;
const EFFECT: u32 = 10 * SEC;
/// Отсчёт после команды «начать» и после паузы.
const SOON: u32 = 5 * SEC;
const RESUME: u32 = 3 * SEC;
/// Дольше пауза не стоит, даже если про неё забыли.
const PAUSE: u32 = 120 * SEC;
const FINISHED: u32 = 10 * SEC;
/// Сколько урона держит усиление, прежде чем останется обычный кирпич.
const HEAVY: u8 = 3 * UNIT;
/// Пули пулемёта разлетаются вбок не дальше стольких пикселей.
const SPREAD: i32 = 1;
/// На столько пикселей рельсотрон доводит луч до врага, задевшего линию краем.
const GUIDE: i32 = 1;
const FLAG_RETURN: u32 = 20 * SEC;
const MAX_PICKUPS: usize = 8;

const ZONE_DELAY: u32 = 20 * SEC;
const ZONE_SHRINK: u32 = 150 * SEC;
const ZONE_DAMAGE_EVERY: u32 = 3 * SEC / 2;

/// Карты сервера; список обновляется на лету.
pub type MapPool = Arc<RwLock<Vec<MapData>>>;

/// Откуда брать карту на каждый раунд.
pub enum MapSource {
    Random(Size),
    /// Случайная, но иногда — подходящая из папки сервера.
    Rotation(MapPool),
    Fixed(MapData),
}

/// В `PointTaken` поле `first` — игрок берёт эту точку впервые за раунд.
pub enum Event {
    RoundStart,
    Kill {
        killer: Option<u32>,
        victim: u32,
    },
    FlagTaken {
        by: u32,
        flag: Team,
    },
    FlagDropped {
        flag: Team,
    },
    FlagReturned {
        flag: Team,
    },
    FlagCaptured {
        by: u32,
        flag: Team,
    },
    PointTaken {
        by: u32,
        point: u8,
        team: Team,
        first: bool,
    },
    PointLost {
        point: u8,
        team: Team,
    },
    /// Метка: её видит только команда автора.
    Call {
        by: u32,
        call: TeamCall,
        pos: (i32, i32),
    },
    /// Отказ в просьбе; видит только сам игрок.
    Denied {
        id: u32,
        why: &'static str,
    },
    RoundEnd {
        winners: Vec<u32>,
        participants: Vec<u32>,
    },
}

/// Сколько всего танк сделал за раунд: для итогов и обучения нейробота.
#[derive(Clone, Copy, Default)]
struct Tally {
    dealt: u16,
    /// Сколько прочности вернул своим.
    healed: u16,
    taken: u16,
    picked: u16,
    returned: u16,
    /// Тактов простоял, поворачиваясь.
    spun: u16,
    shots: u16,
    hits: u16,
    built: u16,
}

fn tank_view(t: &Tank) -> TankView {
    TankView {
        id: t.id,
        x: t.x as i16,
        y: t.y as i16,
        dir: t.dir,
        up: t.up,
        team: t.team,
        class: t.class,
        pivot: t.pivot,
        ghost: t.has(PickupKind::Ghost) && t.reveal == 0,
        hp: t.hp,
        shield: t.shield > 0,
        idle: t.gun.idle.min(IDLE as u32) as u8,
        protected: t.protection > 0,
    }
}

fn bullet_view(b: &Bullet) -> BulletView {
    BulletView {
        x: b.x as i16,
        y: b.y as i16,
        dir: b.dir,
        team: b.team,
        class: b.class,
        heavy: b.pierce || b.damage > b.class.stats().damage,
    }
}

fn pickup_view(p: &Pickup) -> PickupView {
    PickupView { x: p.x as i16, y: p.y as i16, kind: p.kind }
}

struct Tank {
    id: u32,
    name: String,
    bot: Option<BotBrain>,
    team: Team,
    /// Сотые доли прочности, накопленные за урон врагам.
    drained: u16,
    class: Class,
    /// Выбранный игроком класс; применяется в `spawn`, чтобы сменой класса
    /// нельзя было вылечиться посреди боя.
    next_class: Class,
    x: i32,
    y: i32,
    /// На верхнем уровне: на высоте или на мосту, а не под ним.
    up: bool,
    acc: i32,
    /// Начатый поворот, если он в этом бою не мгновенный.
    pivot: Pivot,
    dir: Dir,
    // Намерения. «Защёлки» нужны, чтобы короткое нажатие между тактами не
    // потерялось; сработают они не чаще раза за такт, сколько ни шли пакетов.
    want: Option<Dir>,
    turn: Option<Dir>,
    fire: bool,
    trigger: bool,
    // Состояние.
    alive: bool,
    hp: u8,
    /// Сколько урона ещё примет щит: одно обычное попадание или три пули.
    shield: u8,
    /// Сколько тактов осталось каждому усилению (индекс — `PickupKind`).
    effects: [u32; PickupKind::ALL.len()],
    cooldown: u32,
    gun: gun::Gun,
    protection: u32,
    reveal: u32,
    respawn: u32,
    /// Только что вышел из портала: обратно — лишь съехав с него.
    ported: bool,
    /// Тактов на ремонтной клетке.
    mend: u32,
    /// Откуда прилетел последний снаряд: бот обернётся.
    struck: Option<Dir>,
    /// Сколько тактов хозяин без связи; `None` — на месте.
    away: Option<u32>,
    kit: Kit,
    watching: Option<u32>,
    kills: u16,
    deaths: u16,
    captures: u16,
    assists: u16,
    tally: Tally,
    /// На какой секунде раунда погиб в последний раз.
    fell: Option<u16>,
    /// Что делал за последний шаг обучения.
    #[cfg(feature = "gym")]
    done: neural::Act,
    /// Участвует ли в текущем раунде (опоздавшие в королевскую битву — нет).
    in_round: bool,
}

impl Tank {
    /// Имя для показа. Игрок так назваться не может: скобки и пробел запрещены.
    fn title(&self) -> String {
        let kind = match &self.bot {
            None => return self.name.clone(),
            Some(b) if b.neural() => "AI",
            Some(_) => "BOT",
        };
        format!("[{kind}] {}", self.name)
    }
    fn has(&self, kind: PickupKind) -> bool {
        self.effects[kind as usize] > 0
    }
    /// Пригодится ли предмет прямо сейчас.
    fn wants(&self, kind: PickupKind) -> bool {
        match kind {
            PickupKind::Repair => self.hp < self.class.stats().hp,
            PickupKind::Shield => self.shield == 0,
            PickupKind::Supplies => self.kit.blocks < fort::limits(self.class).max,
            _ => true,
        }
    }
    /// Прочность в крупных единицах: по ней решают боты.
    fn health(&self) -> u8 {
        self.hp.div_ceil(UNIT)
    }
    fn center(&self) -> (i32, i32) {
        (self.x + TANK / 2, self.y + TANK / 2)
    }
    fn covers(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + TANK).contains(&x) && (self.y..self.y + TANK).contains(&y)
    }
    /// Луч прошёл в `GUIDE` от борта: рельсотрон это прощает.
    fn grazed(&self, b: &Bullet) -> bool {
        let (dx, dy) = b.dir.delta();
        self.covers(b.x + dy * GUIDE, b.y + dx * GUIDE) || self.covers(b.x - dy * GUIDE, b.y - dx * GUIDE)
    }
    fn overlaps(&self, x: i32, y: i32) -> bool {
        (self.x - x).abs() < TANK && (self.y - y).abs() < TANK
    }
    /// Хозяин пропал надолго: такой танк не держит ни флаг, ни точку.
    fn abandoned(&self) -> bool {
        self.away.is_some_and(|t| t >= ABANDONED)
    }
    fn enemy_of(&self, id: u32, team: Team) -> bool {
        self.id != id && (team == Team::Solo || self.team != team)
    }
}

struct Bullet {
    x: i32,
    y: i32,
    dir: Dir,
    owner: u32,
    team: Team,
    class: Class,
    /// Где был в начале такта.
    from: (i32, i32),
    damage: u8,
    pierce: bool,
    speed: i32,
    /// Сколько пикселей ещё пролетит.
    range: i32,
    flight: Flight,
    gone: bool,
}

struct Pickup {
    x: i32,
    y: i32,
    kind: PickupKind,
}

struct Flag {
    team: Team,
    home: (i32, i32),
    pos: (i32, i32),
    carrier: Option<u32>,
    dropped: u32,
    /// На каком уровне лежит: под мостом или на нём.
    up: bool,
}

impl Flag {
    fn at_home(&self) -> bool {
        self.carrier.is_none() && self.pos == self.home
    }
}

pub struct Game {
    pub mode: Mode,
    pub map: Map,
    source: MapSource,
    rules: Rules,
    /// Враги, которых сейчас видит команда красных и синих.
    spotted: [Vec<u32>; 2],
    /// Создатель комнаты велел начинать.
    go: bool,
    /// Сколько тактов ещё стоит пауза.
    paused: u32,
    fill: usize,
    skill: Skill,
    /// Боты заказаны поимённо: их число не меняется.
    crew: bool,
    rng: StdRng,
    tick: u32,
    phase: Phase,
    /// Тактов до конца текущей фазы.
    timer: u32,
    elapsed: u32,
    score: [u16; 2],
    tanks: Vec<Tank>,
    bullets: Vec<Bullet>,
    pickups: Vec<Pickup>,
    /// Поставленные блоки, от старых к новым: чей и в какой клетке.
    built: Vec<(u32, usize)>,
    /// Урон кирпичу, которого ещё не хватило на трещину или пролом.
    wear: HashMap<usize, u8>,
    calls: Vec<Call>,
    /// Планы ботов красных и синих.
    plans: [squad::Plan; 2],
    flags: Vec<Flag>,
    points: Vec<ControlPoint>,
    /// Кому уже засчитан в рейтинг захват точки в этом раунде.
    credited: Vec<(String, usize)>,
    zone_center: (i32, i32),
    next_bot: u32,
    fx: Vec<Fx>,
    pub events: Vec<Event>,
    pub changed_tiles: Vec<(u16, Tile)>,
    pub map_replaced: bool,
    pub roster_dirty: bool,
}

impl Game {
    pub fn new(mode: Mode, fill: u8, source: MapSource, seed: u64) -> Self {
        let mut g = Self {
            mode,
            map: Map::empty(16, 12),
            source,
            rules: Rules::usual(mode),
            spotted: Default::default(),
            go: false,
            paused: 0,
            fill: fill.min(MAX_FILL) as usize,
            skill: Skill::Normal,
            crew: false,
            rng: StdRng::seed_from_u64(seed),
            tick: 0,
            phase: Phase::Waiting,
            timer: 0,
            elapsed: 0,
            score: [0; 2],
            tanks: vec![],
            bullets: vec![],
            pickups: vec![],
            built: vec![],
            wear: HashMap::new(),
            calls: vec![],
            plans: Default::default(),
            flags: vec![],
            points: vec![],
            credited: vec![],
            zone_center: (0, 0),
            next_bot: BOT_ID,
            fx: vec![],
            events: vec![],
            changed_tiles: vec![],
            map_replaced: false,
            roster_dirty: true,
        };
        g.new_map();
        g.balance_bots();
        g
    }

    pub fn with_rules(mut self, rules: Rules) -> Self {
        self.rules = rules;
        self
    }

    /// Начать раунд по команде. `false` — ещё не с кем.
    pub fn start(&mut self) -> bool {
        let enough = self.tanks.len() >= 2;
        match self.phase {
            Phase::Waiting => self.go = enough,
            Phase::Countdown => self.timer = self.timer.min(SOON),
            _ => {}
        }
        enough
    }

    pub fn is_warmup(&self) -> bool {
        matches!(self.phase, Phase::Waiting | Phase::Countdown)
    }

    pub fn is_paused(&self) -> bool {
        self.paused > 0
    }

    pub fn pause(&mut self) {
        self.paused = PAUSE;
    }

    /// Продолжаем не сразу: надо успеть взяться за управление.
    pub fn resume_play(&mut self) {
        self.paused = self.paused.min(RESUME);
    }

    /// Ровно эти боты вместо обычных.
    pub fn with_crew(mut self, crew: &[BotSpec]) -> Self {
        (self.crew, self.fill) = (true, 0);
        let old: Vec<u32> = self.tanks.iter().filter(|t| t.bot.is_some()).map(|t| t.id).collect();
        old.into_iter().for_each(|id| self.remove_tank(id));
        for spec in crew.iter().take(MAX_FILL as usize) {
            let team = match spec.team {
                _ if !self.mode.has_teams() => Team::Solo,
                Team::Solo => self.pick_team(true),
                team => team,
            };
            self.add_bot(team, spec.skill, spec.class);
        }
        self
    }

    pub fn with_skill(mut self, skill: Skill) -> Self {
        self.skill = skill;
        self.tanks.iter_mut().filter_map(|t| t.bot.as_mut()).for_each(|b| b.set_skill(skill));
        self
    }

    // ------------------------------------------------------------ участники

    pub fn is_playing(&self) -> bool {
        self.phase == Phase::Playing
    }

    pub fn bots(&self) -> usize {
        self.tanks.iter().filter(|t| t.bot.is_some()).count()
    }

    pub fn name(&self, id: u32) -> String {
        self.get(id).map_or_else(|| "?".into(), |t| t.title())
    }

    pub fn team(&self, id: u32) -> Team {
        self.get(id).map_or(Team::Solo, |t| t.team)
    }

    /// Есть ли среди противников игрока живые люди (для честного рейтинга).
    pub fn has_human_enemy(&self, id: u32) -> bool {
        let team = self.team(id);
        self.tanks.iter().any(|t| t.bot.is_none() && t.in_round && t.enemy_of(id, team))
    }

    /// `want` — желаемая команда, `Solo` — любая.
    pub fn join(&mut self, id: u32, name: String, class: Class, want: Team) {
        let mut team = self.pick_team(false);
        if self.mode.has_teams() && want != Team::Solo && want != team {
            if self.has_place(want) {
                team = want;
            } else {
                self.events.push(Event::Denied {
                    id, why: "В этой команде нет мест: вы играете за другую"
                });
            }
        }
        self.add_tank(id, name, team, class, None);
        self.balance_bots();
    }

    pub fn set_class(&mut self, id: u32, class: Class) {
        if let Some(t) = self.tanks.iter_mut().find(|t| t.id == id) {
            t.next_class = class;
        }
    }

    /// Связь потеряна: танк остаётся на поле, стоит и уязвим. Спастись
    /// обрывом от гибели нельзя.
    pub fn hold(&mut self, id: u32) {
        self.input(id, None, false);
        if let Some(t) = self.tanks.iter_mut().find(|t| t.id == id) {
            (t.away, t.turn, t.trigger, t.kit.asked) = (Some(0), None, false, false);
            self.roster_dirty = true;
        }
    }

    /// Игрок вернулся с новым номером соединения: передаём ему всё своё.
    pub fn resume(&mut self, old: u32, new: u32) {
        let swap = |id: &mut u32| {
            if *id == old {
                *id = new;
            }
        };
        for t in &mut self.tanks {
            swap(&mut t.id);
            if let Some(w) = t.watching.as_mut() {
                swap(w);
            }
            if let Some(target) = t.bot.as_mut().and_then(|b| b.target.as_mut()) {
                swap(target);
            }
            if t.id == new {
                (t.away, t.want, t.turn, t.fire, t.trigger) = (None, None, None, false, false);
            }
        }
        self.bullets.iter_mut().for_each(|b| swap(&mut b.owner));
        self.built.iter_mut().for_each(|b| swap(&mut b.0));
        self.calls.iter_mut().for_each(|c| swap(&mut c.by));
        self.flags.iter_mut().filter_map(|f| f.carrier.as_mut()).for_each(swap);
        self.points.iter_mut().for_each(|p| p.rename(old, new));
        self.roster_dirty = true;
    }

    pub fn leave(&mut self, id: u32) {
        self.remove_tank(id);
        self.balance_bots();
    }

    fn get(&self, id: u32) -> Option<&Tank> {
        self.tanks.iter().find(|t| t.id == id)
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.tanks.iter().position(|t| t.id == id)
    }

    /// Команда, где меньше людей (для бота — где меньше участников).
    fn pick_team(&self, for_bot: bool) -> Team {
        if !self.mode.has_teams() {
            return Team::Solo;
        }
        let load = |team| {
            let all = self.tanks.iter().filter(|t| t.team == team);
            let humans = all.clone().filter(|t| t.bot.is_none()).count();
            // Заказанные боты никуда не денутся, поэтому считаем и их.
            (if for_bot || self.crew { 0 } else { humans }, all.count())
        };
        if load(Team::Red) <= load(Team::Blue) {
            Team::Red
        } else {
            Team::Blue
        }
    }

    /// Можно ли сесть в команду по желанию: силы должны уравнять боты, а без
    /// них — разница не больше одного человека.
    fn has_place(&self, team: Team) -> bool {
        if self.crew {
            return true; // такой расклад и заказывали
        }
        let humans =
            |own: bool| self.tanks.iter().filter(|t| t.bot.is_none() && (t.team == team) == own).count();
        humans(true) < (self.fill / 2).max(humans(false) + 1)
    }

    fn add_tank(&mut self, id: u32, name: String, team: Team, class: Class, bot: Option<BotBrain>) {
        // В идущую королевскую битву войти нельзя: только зрителем.
        let late = self.mode == Mode::Royale && self.is_playing();
        self.tanks.push(Tank {
            id,
            name,
            bot,
            team,
            class,
            next_class: class,
            x: 0,
            y: 0,
            acc: 0,
            pivot: None,
            dir: Dir::Up,
            want: None,
            turn: None,
            fire: false,
            trigger: false,
            alive: false,
            hp: 0,
            shield: 0,
            effects: Default::default(),
            cooldown: 0,
            gun: gun::Gun::new(class),
            protection: 0,
            reveal: 0,
            respawn: 0,
            ported: false,
            mend: 0,
            drained: 0,
            up: false,
            struck: None,
            away: None,
            kit: Kit::new(self.mode, class),
            watching: None,
            kills: 0,
            deaths: 0,
            captures: 0,
            assists: 0,
            tally: Tally::default(),
            fell: None,
            #[cfg(feature = "gym")]
            done: neural::Act::default(),
            in_round: !late,
        });
        if !late {
            self.spawn(self.tanks.len() - 1);
        }
        self.roster_dirty = true;
    }

    fn remove_tank(&mut self, id: u32) {
        self.drop_flag(id);
        self.crumble_all(id);
        self.tanks.retain(|t| t.id != id);
        self.roster_dirty = true;
    }

    fn add_bot(&mut self, team: Team, skill: Skill, class: Option<Class>) {
        let id = self.next_bot;
        self.next_bot = id.checked_add(1).unwrap_or(BOT_ID);
        let (name, persona) = self.pick_bot(class);
        let brain = BotBrain::new(persona, skill);
        let class = class.unwrap_or_else(|| persona.class(self.mode));
        self.add_tank(id, name.to_string(), team, class, Some(brain));
    }

    fn balance_bots(&mut self) {
        if self.crew {
            return;
        }
        if self.mode == Mode::Royale && self.is_playing() {
            return; // состав королевской битвы фиксируется на старте
        }
        let humans = self.tanks.len() - self.bots();
        let want = self.fill.saturating_sub(humans);
        while self.bots() < want {
            self.add_bot(self.pick_team(true), self.skill, None);
        }
        while self.bots() > want {
            let count = |team| self.tanks.iter().filter(|t| t.team == team).count();
            let big = if count(Team::Red) > count(Team::Blue) { Team::Red } else { Team::Blue };
            let victim =
                self.tanks.iter().filter(|t| t.bot.is_some()).max_by_key(|t| t.team == big).map(|t| t.id);
            match victim {
                Some(id) => self.remove_tank(id),
                None => break,
            }
        }
    }

    pub fn input(&mut self, id: u32, dir: Option<Dir>, fire: bool) {
        if let Some(t) = self.tanks.iter_mut().find(|t| t.id == id && t.bot.is_none()) {
            t.want = dir;
            t.fire = fire;
            t.turn = dir.or(t.turn);
            t.trigger |= fire;
        }
    }

    // ------------------------------------------------------------ раунды

    fn new_map(&mut self) {
        self.map = self.pick_map();
        let (w, h) = (self.map.w, self.map.h);
        self.changed_tiles.clear();
        self.map_replaced = true;
        self.bullets.clear();
        self.pickups.clear();
        self.built.clear();
        self.calls.clear();
        self.plans = Default::default();
        self.flags.clear();
        if self.mode == Mode::Ctf {
            let bases = self.map.bases;
            for (team, (bx, by)) in [Team::Red, Team::Blue].into_iter().zip(bases) {
                let home = (bx * TILE + TILE / 2, by * TILE + TILE / 2);
                self.flags.push(Flag {
                    team,
                    home,
                    pos: home,
                    carrier: None,
                    dropped: 0,
                    up: self.map.high(bx, by),
                });
            }
        }
        self.points.clear();
        if self.mode == Mode::Control {
            self.points = self.map.points.iter().map(|p| ControlPoint::new(*p)).collect();
        }
        // Финальная точка зоны — в средней части карты.
        let (pw, ph) = (w * TILE, h * TILE);
        self.zone_center = (self.rng.gen_range(pw / 4..pw * 3 / 4), self.rng.gen_range(ph / 4..ph * 3 / 4));
    }

    fn pick_map(&mut self) -> Map {
        let size = match &self.source {
            MapSource::Fixed(d) => return Map::from_data(d),
            MapSource::Random(size) => *size,
            MapSource::Rotation(pool) => {
                let pool = pool.read().unwrap();
                // Маленькая арена для королевской битвы не годится.
                let fits = |m: &&MapData| match self.mode {
                    Mode::Ctf => m.bases.is_some(),
                    Mode::Royale => m.w >= 60,
                    Mode::Control => !m.points.is_empty(),
                    _ => true,
                };
                let list: Vec<&MapData> = pool.iter().filter(fits).collect();
                if let (Some(d), true) = (list.choose(&mut self.rng), self.rng.gen()) {
                    return Map::from_data(d);
                }
                Size::default_for(self.mode)
            }
        };
        let (w, h) = size.dims();
        let mut generate = || Map::generate(w as i32, h as i32, &mut self.rng);
        let mut map = generate();
        // Для захвата точек середина карты должна быть проходимой: тогда
        // средняя точка стоит ровно посередине и стороны равны.
        for _ in 0..50 {
            if self.mode != Mode::Control || map.points.contains(&(w - 1, h - 1)) {
                break;
            }
            map = generate();
        }
        map
    }

    fn reset_round(&mut self) {
        self.score = [0; 2];
        self.elapsed = 0;
        self.credited.clear();
        for t in &mut self.tanks {
            (t.kills, t.deaths, t.captures, t.assists) = (0, 0, 0, 0);
            t.alive = false;
            t.in_round = true;
            (t.tally, t.fell) = (Tally::default(), None);
            t.kit = Kit::new(self.mode, t.next_class);
            t.watching = None;
        }
        self.new_map();
        for i in 0..self.tanks.len() {
            // Отсутствующий появится, когда вернётся; в битве опоздать нельзя.
            if self.tanks[i].away.is_some() && self.mode != Mode::Royale {
                self.tanks[i].respawn = SEC;
            } else {
                self.spawn(i);
            }
        }
        self.roster_dirty = true;
    }

    fn round_ticks(&self) -> u32 {
        match self.mode {
            Mode::Royale => ZONE_DELAY + ZONE_SHRINK,
            _ => self.rules.minutes as u32 * 60 * SEC,
        }
    }

    pub fn step(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        self.fx.clear();
        if self.paused > 0 {
            self.paused -= 1;
            return;
        }
        self.timer = self.timer.saturating_sub(1);
        let enough = self.tanks.len() >= 2;
        match self.phase {
            Phase::Waiting if enough && (self.go || !self.rules.manual) => {
                self.phase = Phase::Countdown;
                self.timer = if self.go { SOON } else { self.rules.warmup as u32 * SEC };
                self.go = false;
            }
            Phase::Countdown if !enough => self.phase = Phase::Waiting,
            Phase::Countdown if self.timer == 0 => {
                self.reset_round();
                self.phase = Phase::Playing;
                self.timer = self.round_ticks();
                self.events.push(Event::RoundStart);
            }
            Phase::Finished(_) => {
                if self.timer == 0 {
                    self.phase = Phase::Waiting;
                    self.balance_bots();
                    self.reset_round();
                }
                return;
            }
            _ => {}
        }

        self.calls_tick();
        self.squads_tick();
        for i in 0..self.tanks.len() {
            self.bot_think(i);
            self.tank_tick(i);
        }
        let fastest = self.bullets.iter().map(|b| b.speed).max().unwrap_or(0);
        self.bullets.iter_mut().for_each(|b| b.from = (b.x, b.y));
        for k in 0..fastest {
            self.bullets_step(k);
        }
        let bullets = std::mem::take(&mut self.bullets);
        bullets.iter().for_each(|b| self.beam(b));
        self.bullets = bullets;
        self.pickups_tick();
        self.flags_tick();
        self.points_tick();
        self.spot();
        if self.is_playing() {
            self.elapsed += 1;
            self.zone_tick();
            self.check_win();
        }
    }

    /// Сколько нужно для победы.
    fn goal(&self) -> u16 {
        self.rules.goal.unwrap_or_else(|| match self.mode {
            Mode::Ffa => FFA_FRAGS,
            Mode::Ctf => CTF_CAPTURES,
            Mode::Control => control_goal(self.points.len()),
            _ => TEAM_FRAGS,
        })
    }

    fn check_win(&mut self) {
        let time_up = self.timer == 0;
        let goal = self.goal();
        let leaders = |key: &dyn Fn(&Tank) -> u16| -> Vec<u32> {
            let best = self.tanks.iter().map(key).max().unwrap_or(0);
            self.tanks.iter().filter(|t| best > 0 && key(t) == best).map(|t| t.id).collect()
        };
        let winners: Vec<u32> = match self.mode {
            Mode::Ffa => {
                if !time_up && !self.tanks.iter().any(|t| t.kills >= goal) {
                    return;
                }
                leaders(&|t| t.kills)
            }
            Mode::Teams | Mode::Ctf | Mode::Control => {
                if !time_up && self.score.iter().all(|s| *s < goal) {
                    return;
                }
                let team = match self.score[0].cmp(&self.score[1]) {
                    std::cmp::Ordering::Greater => Some(Team::Red),
                    std::cmp::Ordering::Less => Some(Team::Blue),
                    std::cmp::Ordering::Equal => None,
                };
                self.tanks.iter().filter(|t| Some(t.team) == team).map(|t| t.id).collect()
            }
            // Время не ограничено: сомкнувшаяся зона добьёт оставшихся.
            Mode::Royale => {
                let alive: Vec<u32> = self.tanks.iter().filter(|t| t.alive).map(|t| t.id).collect();
                if alive.len() > 1 {
                    return;
                }
                alive
            }
        };
        let winner = match winners[..] {
            [] => Winner::Draw,
            [id, ..] if self.mode.has_teams() => Winner::Team(self.team(id)),
            [id] => Winner::Player(self.name(id)),
            _ => Winner::Draw,
        };
        let participants = self.tanks.iter().filter(|t| t.in_round).map(|t| t.id).collect();
        let winners = if winner == Winner::Draw { vec![] } else { winners };
        self.events.push(Event::RoundEnd { winners, participants });
        self.phase = Phase::Finished(winner);
        self.timer = FINISHED;
        self.roster_dirty = true;
    }

    // ------------------------------------------------------------ танки

    fn spawn(&mut self, i: usize) {
        let place = self.spawn_place(i);
        let t = &mut self.tanks[i];
        let team = t.team;
        let Some((x, y)) = place else {
            t.respawn = SEC; // тесно — попробуем через секунду
            return;
        };
        (t.ported, t.mend, t.struck) = (false, 0, None);
        t.up = self.map.high(x / TILE, y / TILE);
        (t.x, t.y, t.acc, t.pivot) = (x, y, 0, None);
        t.dir = if team == Team::Blue { Dir::Left } else { Dir::Right };
        t.class = t.next_class;
        (t.alive, t.hp, t.shield) = (true, t.class.stats().hp, 0);
        (t.turn, t.trigger) = (None, false);
        t.effects = Default::default();
        (t.cooldown, t.reveal, t.respawn) = (0, 0, 0);
        t.gun = gun::Gun::new(t.class);
        t.drained = 0;
        t.protection = PROTECTION;
        self.roster_dirty = true;
    }

    fn tank_tick(&mut self, i: usize) {
        if let Some(gone) = &mut self.tanks[i].away {
            *gone += 1;
            if *gone == ABANDONED {
                self.drop_flag(self.tanks[i].id);
            }
        }
        let carrying = self.flags.iter().any(|f| f.carrier == Some(self.tanks[i].id));
        let t = &mut self.tanks[i];
        if !t.alive {
            (t.turn, t.trigger, t.kit.asked) = (None, false, false);
            if t.respawn > 0 && t.away.is_none() {
                t.respawn -= 1;
                if t.respawn == 0 {
                    self.spawn(i);
                }
            }
            return;
        }
        let timers = [&mut t.cooldown, &mut t.protection, &mut t.reveal];
        for c in timers.into_iter().chain(&mut t.effects) {
            *c = c.saturating_sub(1);
        }
        let rapid = t.has(PickupKind::Rapid);
        t.gun.tick(t.class, rapid);
        if self.build_tick(i) {
            return;
        }
        let t = &mut self.tanks[i];
        let stats = t.class.stats();

        let turn = t.turn.take();
        let want = t.want.or(turn);
        let go = motion::steer(&mut t.dir, &mut t.pivot, want, self.rules.slow_turn);
        t.tally.spun = t.tally.spun.saturating_add(t.pivot.is_some() as u16);
        if let Some(d) = go {
            t.acc += motion::speed(t.class, t.has(PickupKind::Speed), carrying, self.map.under((t.x, t.y)));
            while self.tanks[i].acc >= motion::SUBPIXEL {
                self.tanks[i].acc -= motion::SUBPIXEL;
                self.move_one(i, d);
            }
        }
        self.terrain_tick(i);

        let aside = self.rng.gen_range(-SPREAD..=SPREAD);
        let t = &mut self.tanks[i];
        let trigger = std::mem::take(&mut t.trigger);
        let wants = (t.fire || trigger) && t.ready_in() == 0;
        if t.class == Class::Mechanic {
            if wants {
                self.zap(i, rapid);
            }
        } else if wants {
            t.cooldown = if rapid { stats.cooldown / 2 } else { stats.cooldown };
            t.gun.shoot();
            t.protection = 0; // стрелять под неуязвимостью нельзя
            t.reveal = REVEAL;
            t.tally.shots += 1;
            let ((cx, cy), (dx, dy)) = (t.center(), t.dir.delta());
            let aside = if t.class == Class::Assault { aside } else { 0 };
            let (cx, cy) = (cx + dy.abs() * aside, cy + dx.abs() * aside);
            self.bullets.push(Bullet {
                x: cx + dx * 2,
                y: cy + dy * 2,
                dir: t.dir,
                owner: t.id,
                team: t.team,
                class: t.class,
                from: (cx + dx * 2, cy + dy * 2),
                damage: if t.has(PickupKind::Power) { stats.damage * 2 } else { stats.damage },
                pierce: t.has(PickupKind::Pierce),
                speed: stats.bullet_speed,
                range: stats.range,
                flight: Flight::new((cx, cy), t.up),
                gone: false,
            });
        }
    }

    /// Кого достаёт разряд в передней половине круга: врага прямо по курсу, а нет
    /// такого — ближайшего, и самого побитого из своих.
    fn zap_targets(&self, i: usize) -> (Option<usize>, Option<usize>) {
        let me = &self.tanks[i];
        let (x, y) = me.center();
        let far = |t: &Tank| (t.center().0 - x).pow(2) + (t.center().1 - y).pow(2);
        let (fx, fy) = me.dir.delta();
        let ahead = |t: &Tank| (t.center().0 - x) * fx + (t.center().1 - y) * fy >= 0;
        let aside = |t: &Tank| ((t.center().0 - x) * fy).abs() + ((t.center().1 - y) * fx).abs();
        let near: Vec<usize> = (0..self.tanks.len())
            .filter(|k| {
                let t = &self.tanks[*k];
                *k != i && t.alive && ahead(t) && far(t) <= me.class.stats().range.pow(2)
            })
            .filter(|k| {
                let t = &self.tanks[*k];
                let open = sight::sight(&self.map, ((x, y), me.up), (t.center(), t.up));
                open || me.has(PickupKind::Pierce)
            })
            .collect();
        let enemy = |k: &usize| self.tanks[*k].enemy_of(me.id, me.team);
        let foe = |k: &usize| enemy(k) && self.tanks[*k].protection == 0 && self.sees(me, &self.tanks[*k]);
        let hurt = |k: &usize| !enemy(k) && self.tanks[*k].hp < self.tanks[*k].class.stats().hp;
        (
            near.iter().copied().filter(foe).min_by_key(|k| {
                let t = &self.tanks[*k];
                (aside(t) > TANK / 2, far(t))
            }),
            near.iter().copied().filter(hurt).min_by_key(|k| self.tanks[*k].hp),
        )
    }

    /// Разряд механика. Целиться не надо; если рядом никого, он режет кирпич
    /// перед собой. Впустую заряд не тратится.
    fn zap(&mut self, i: usize, rapid: bool) {
        let (foe, mate) = self.zap_targets(i);
        let me = &self.tanks[i];
        let (stats, (x, y), id, team) = (me.class.stats(), me.center(), me.id, me.team);
        let power = if me.has(PickupKind::Power) { 2 } else { 1 };
        let (pierce, (tx, ty)) = (me.has(PickupKind::Pierce), me.cell_ahead(me.dir));
        let breaks = |t| {
            matches!(t, Tile::Brick | Tile::CrackedBrick | Tile::Heavy | Tile::Barrel)
                || (pierce && t == Tile::Steel)
        };
        let wall = self.map.index(tx, ty).filter(|at| breaks(self.map.tiles[*at]));
        let wall = wall.filter(|_| foe.is_none() && mate.is_none());
        if foe.is_none() && mate.is_none() && wall.is_none() {
            return;
        }
        let t = &mut self.tanks[i];
        t.cooldown = if rapid { stats.cooldown / 2 } else { stats.cooldown };
        t.gun.shoot();
        (t.protection, t.reveal) = (0, REVEAL);
        let arc = |to: (i32, i32), heal| FxKind::Arc((to.0 - x) as i8, (to.1 - y) as i8, heal);
        if let Some(k) = mate {
            let t = &mut self.tanks[k];
            let healed = (stats.heal * power).min(t.class.stats().hp - t.hp);
            t.hp += healed;
            let to = t.center();
            self.tanks[i].tally.healed += healed as u16;
            self.add_fx(arc(to, true), x, y);
        }
        if let Some(k) = foe {
            self.tanks[i].tally.shots += 1;
            self.tanks[i].tally.hits += 1;
            let to = self.tanks[k].center();
            let (dx, dy) = (x - to.0, y - to.1);
            self.tanks[k].struck = Some(match dx.abs() > dy.abs() {
                true if dx < 0 => Dir::Left,
                true => Dir::Right,
                false if dy < 0 => Dir::Up,
                false => Dir::Down,
            });
            self.add_fx(arc(to, false), x, y);
            self.damage(k, Some(id), stats.damage * power);
        }
        if let Some(at) = wall {
            self.add_fx(arc((tx * TILE + TILE / 2, ty * TILE + TILE / 2), false), x, y);
            if self.map.tiles[at] == Tile::Barrel {
                self.explode(at, id, team);
            } else {
                self.chip(at, stats.damage * power, pierce);
            }
        }
    }

    fn move_one(&mut self, i: usize, d: Dir) {
        let me = &self.tanks[i];
        let others = self.tanks.iter().filter(|t| t.alive && t.id != me.id).map(|t| ((t.x, t.y), t.up));
        let (to, up) = motion::advance(&self.map, ((me.x, me.y), me.up), d, others);
        let t = &mut self.tanks[i];
        (t.x, t.y, t.up) = (to.0, to.1, up);
    }

    fn damage(&mut self, i: usize, from: Option<u32>, amount: u8) {
        let t = &mut self.tanks[i];
        if !t.alive || (from.is_some() && t.protection > 0) {
            return;
        }
        t.kit.site = None; // попадание срывает стройку
        t.mend = 0;
        if from.is_some() && t.shield > 0 {
            t.shield = t.shield.saturating_sub(amount);
            return;
        }
        let lost = amount.min(t.hp) as u16;
        t.hp -= lost as u8;
        t.tally.taken += lost;
        let survived = t.hp > 0;
        let respawn = self.rules.respawn as u32 * SEC;
        if let Some(k) = from.and_then(|id| self.index_of(id)) {
            self.tanks[k].tally.dealt += lost;
            self.drain(k, lost);
        }
        if survived {
            return;
        }
        let t = &mut self.tanks[i];
        t.alive = false;
        t.watching = from;
        t.respawn = if self.mode == Mode::Royale && self.phase == Phase::Playing { 0 } else { respawn };
        let (victim, (cx, cy)) = (t.id, t.center());
        self.add_fx(FxKind::Explosion, cx, cy);
        self.drop_flag(victim);
        if self.is_playing() {
            self.tanks[i].deaths += 1;
            self.tanks[i].fell = Some((self.elapsed / SEC) as u16);
            if let Some(k) = from.and_then(|id| self.index_of(id)) {
                self.tanks[k].kills += 1;
                if let (Mode::Teams, Some(s)) = (self.mode, self.tanks[k].team.index()) {
                    self.score[s] += 1;
                }
            }
            self.events.push(Event::Kill { killer: from, victim });
        }
        self.roster_dirty = true;
    }

    /// Часть нанесённого урона чинит стрелка; доли копятся до целой единицы.
    fn drain(&mut self, k: usize, lost: u16) {
        let t = &mut self.tanks[k];
        let stats = t.class.stats();
        if !t.alive || t.hp >= stats.hp {
            t.drained = 0;
            return;
        }
        t.drained += lost * stats.drain;
        let back = t.drained / 100;
        t.drained %= 100;
        if back > 0 {
            t.hp = (t.hp + back as u8).min(stats.hp);
            let (x, y) = t.center();
            self.add_fx(FxKind::Arc(0, 0, true), x, y);
        }
    }

    fn add_fx(&mut self, kind: FxKind, x: i32, y: i32) {
        self.fx.push(Fx { kind, x: x as i16, y: y as i16 });
    }

    // ------------------------------------------------------------ снаряды

    /// Подшаг `k`: каждый снаряд сдвигается не больше чем на пиксель, поэтому
    /// даже быстрый не проскочит сквозь стену или танк.
    fn bullets_step(&mut self, k: i32) {
        let mut bullets = std::mem::take(&mut self.bullets);
        for b in bullets.iter_mut().filter(|b| k < b.speed) {
            if b.range == 0 {
                b.gone = true;
                self.splash(b, None);
                continue;
            }
            b.range -= 1;
            let (dx, dy) = b.dir.delta();
            (b.x, b.y) = (b.x + dx, b.y + dy);
            let (tx, ty) = (b.x.div_euclid(TILE), b.y.div_euclid(TILE));
            let tile = self.map.tile(tx, ty);
            if !b.flight.enter(&self.map, (b.x, b.y)) {
                b.gone = true;
                self.add_fx(FxKind::Hit, b.x - dx, b.y - dy);
                self.splash(b, None);
                continue;
            }
            if tile.blocks_bullet() {
                b.gone = true;
                self.add_fx(FxKind::Hit, b.x - dx, b.y - dy);
                self.splash(b, None);
                if let (Tile::Barrel, Some(at)) = (tile, self.map.index(tx, ty)) {
                    self.explode(at, b.owner, b.team);
                    continue;
                }
                // За краем карты индекса нет: границу не пробить.
                if let Some(i) = self.map.index(tx, ty) {
                    self.chip(i, b.damage, b.pierce);
                }
                continue;
            }
            let hit = self.tanks.iter().position(|t| {
                let hit = t.covers(b.x, b.y) || b.class == Class::Sniper && t.grazed(b);
                t.alive && t.enemy_of(b.owner, b.team) && hit && b.flight.hits(&self.map, t.up)
            });
            if let Some(i) = hit {
                b.gone = true;
                self.add_fx(FxKind::Hit, b.x, b.y);
                self.tanks[i].struck = Some(b.dir.back());
                if let Some(k) = self.index_of(b.owner) {
                    self.tanks[k].tally.hits += 1;
                }
                self.damage(i, Some(b.owner), b.damage);
                self.splash(b, Some(i));
            }
        }
        // Встречные снаряды сбивают друг друга.
        for i in 0..bullets.len() {
            for j in i + 1..bullets.len() {
                let (a, b) = (&bullets[i], &bullets[j]);
                let hostile = a.owner != b.owner && (a.team == Team::Solo || a.team != b.team);
                let hostile = hostile && a.flight.up() == b.flight.up();
                if hostile && !a.gone && !b.gone && (a.x - b.x).abs() + (a.y - b.y).abs() <= 1 {
                    let (x, y, lost) = (a.x, a.y, a.damage.min(b.damage));
                    // Пуля снаряд лишь ослабляет, равные гасят друг друга.
                    for n in [i, j] {
                        bullets[n].damage -= lost;
                        bullets[n].gone = bullets[n].damage == 0;
                    }
                    self.add_fx(FxKind::Hit, x, y);
                }
            }
        }
        bullets.iter().filter(|b| b.gone).for_each(|b| self.beam(b));
        bullets.retain(|b| !b.gone);
        self.bullets = bullets;
    }

    /// Снаряд гаубицы взрывается, где бы ни закончил путь: задевает всех врагов
    /// рядом, даже за углом. `direct` уже получил своё.
    fn splash(&mut self, b: &Bullet, direct: Option<usize>) {
        let stats = b.class.stats();
        if stats.splash == 0 {
            return;
        }
        self.add_fx(FxKind::Blast, b.x, b.y);
        let amount = stats.splash * (b.damage / stats.damage).max(1);
        let mut hit = false;
        for i in (0..self.tanks.len()).filter(|i| Some(*i) != direct) {
            let t = &self.tanks[i];
            let (x, y) = t.center();
            let close = (x - b.x).pow(2) + (y - b.y).pow(2) <= SPLASH * SPLASH;
            if close && t.alive && t.enemy_of(b.owner, b.team) && b.flight.up() == t.up {
                self.damage(i, Some(b.owner), amount);
                hit = true;
            }
        }
        if let Some(k) = self.index_of(b.owner).filter(|_| hit && direct.is_none()) {
            self.tanks[k].tally.hits += 1;
        }
    }

    fn beam(&mut self, b: &Bullet) {
        let len = (b.x - b.from.0).abs() + (b.y - b.from.1).abs();
        if b.class == Class::Sniper && len > 0 {
            self.add_fx(FxKind::Beam(b.dir, len as u8), b.x, b.y);
        }
    }

    /// Урон стене: кирпич держит две крупные единицы, после первой он в трещинах.
    fn chip(&mut self, at: usize, damage: u8, pierce: bool) {
        let whole = match self.map.tiles[at] {
            _ if pierce => 0,
            Tile::Steel => return,
            Tile::Brick => 2 * UNIT,
            Tile::Heavy => HEAVY,
            _ => UNIT,
        };
        let worn = self.wear.remove(&at).unwrap_or(0) + damage;
        if self.map.tiles[at] == Tile::Heavy && !pierce {
            if worn >= whole {
                self.set_tile(at, Tile::Brick);
            } else {
                self.wear.insert(at, worn);
            }
        } else if worn >= whole {
            self.set_tile(at, Tile::Floor);
        } else if worn >= UNIT {
            self.set_tile(at, Tile::CrackedBrick);
            self.wear.insert(at, worn - UNIT);
        } else {
            self.wear.insert(at, worn);
        }
    }

    // ------------------------------------------------------------ предметы, флаги, зона

    fn pickups_tick(&mut self) {
        // Чем больше карта, тем чаще и больше предметов.
        let area = (self.map.w * self.map.h) as u32;
        let base = if self.mode == Mode::Royale { 3 * SEC } else { 6 * SEC };
        let every = (base * 768 / area).max(SEC / 2);
        let limit = MAX_PICKUPS * area as usize / 768;
        let (every, limit) = match self.rules.loot {
            Loot::None => return,
            Loot::Normal => (every, limit),
            Loot::Plenty => ((every / 3).max(1), limit * 2),
        };
        if self.tick.is_multiple_of(every) && self.pickups.len() < limit {
            let (tx, ty) = (self.rng.gen_range(0..self.map.w), self.rng.gen_range(0..self.map.h));
            let (x, y) = (tx * TILE + TILE / 2, ty * TILE + TILE / 2);
            let taken = self.pickups.iter().any(|p| (p.x, p.y) == (x, y))
                || self.flags.iter().any(|f| f.home == (x, y));
            if self.map.reachable(tx, ty) && self.map.tile(tx, ty) == Tile::Floor && !taken {
                // В битве блоки добывают только так: ящики там чаще.
                let crate_drop = self.mode == Mode::Royale && self.rng.gen_bool(0.2);
                let kind = if crate_drop {
                    PickupKind::Supplies
                } else {
                    PickupKind::ALL[self.rng.gen_range(0..PickupKind::ALL.len())]
                };
                self.pickups.push(Pickup { x, y, kind });
            }
        }
        let mut taken = vec![];
        let tanks = &mut self.tanks;
        self.pickups.retain(|p| {
            let picker = |t: &&mut Tank| t.alive && t.covers(p.x, p.y) && t.wants(p.kind);
            let Some(t) = tanks.iter_mut().find(picker) else { return true };
            match p.kind {
                PickupKind::Repair => t.hp = t.class.stats().hp,
                PickupKind::Shield => t.shield = UNIT,
                PickupKind::Supplies => t.kit.add_crate(t.class),
                timed => t.effects[timed as usize] = EFFECT,
            }
            t.tally.picked += 1;
            taken.push((p.x, p.y));
            false
        });
        for (x, y) in taken {
            self.add_fx(FxKind::Pickup, x, y);
        }
    }

    fn drop_flag(&mut self, id: u32) {
        for f in self.flags.iter_mut().filter(|f| f.carrier == Some(id)) {
            f.carrier = None;
            f.dropped = FLAG_RETURN;
            self.events.push(Event::FlagDropped { flag: f.team });
        }
    }

    fn flags_tick(&mut self) {
        if !self.is_playing() {
            return;
        }
        for i in 0..self.flags.len() {
            let f = &mut self.flags[i];
            if let Some(id) = f.carrier {
                if let Some(t) = self.tanks.iter().find(|t| t.id == id) {
                    (f.pos, f.up) = (t.center(), t.up);
                }
                continue;
            }
            let near = |t: &&Tank| {
                let (cx, cy) = t.center();
                t.alive
                    && !t.abandoned()
                    && self.map.same_floor(((t.x, t.y), t.up), (f.pos, f.up))
                    && (cx - f.pos.0).abs() <= 3
                    && (cy - f.pos.1).abs() <= 3
            };
            if f.at_home() {
                if let Some(t) = self.tanks.iter().filter(near).find(|t| t.team != f.team) {
                    f.carrier = Some(t.id);
                    self.events.push(Event::FlagTaken { by: t.id, flag: f.team });
                }
                continue;
            }
            f.dropped = f.dropped.saturating_sub(1);
            let by = self.tanks.iter().position(|t| near(&t));
            if let Some(t) = by.map(|k| &mut self.tanks[k]).filter(|t| t.team == f.team) {
                t.tally.returned += 1;
            }
            match by.map(|k| &self.tanks[k]) {
                Some(t) if t.team != f.team => {
                    f.carrier = Some(t.id);
                    self.events.push(Event::FlagTaken { by: t.id, flag: f.team });
                }
                None if f.dropped > 0 => {}
                _ => {
                    f.pos = f.home;
                    self.events.push(Event::FlagReturned { flag: f.team });
                }
            }
        }
        // Захват: довезти чужой флаг до своего, пока свой на месте.
        for own in 0..self.flags.len() {
            let other = 1 - own;
            let Some(id) = self.flags[other].carrier else { continue };
            let (home, pos) = (self.flags[own].home, self.flags[other].pos);
            if self.flags[own].at_home() && (pos.0 - home.0).abs() <= 3 && (pos.1 - home.1).abs() <= 3 {
                let f = &mut self.flags[other];
                (f.carrier, f.pos) = (None, f.home);
                let flag = f.team;
                self.score[own] += 1;
                if let Some(i) = self.index_of(id) {
                    self.tanks[i].captures += 1;
                }
                self.events.push(Event::FlagCaptured { by: id, flag });
                self.roster_dirty = true;
            }
        }
    }

    fn zone(&self) -> Option<Zone> {
        self.zone_at(self.elapsed)
    }

    /// Зона через `elapsed` тактов от начала раунда.
    fn zone_at(&self, elapsed: u32) -> Option<Zone> {
        if self.mode != Mode::Royale || !self.is_playing() {
            return None;
        }
        let t = elapsed.saturating_sub(ZONE_DELAY).min(ZONE_SHRINK) as i32;
        let total = ZONE_SHRINK as i32;
        let lerp = |a: i32, b: i32| (a + (b - a) * t / total) as i16;
        let ((cx, cy), (w, h)) = (self.zone_center, (self.map.w * TILE, self.map.h * TILE));
        // В конце x1 < x0: безопасного места не остаётся.
        Some(Zone { x0: lerp(0, cx), y0: lerp(0, cy), x1: lerp(w - 1, cx - 1), y1: lerp(h - 1, cy - 1) })
    }

    fn in_zone(z: &Zone, (x, y): (i32, i32)) -> bool {
        (z.x0 as i32..=z.x1 as i32).contains(&x) && (z.y0 as i32..=z.y1 as i32).contains(&y)
    }

    fn zone_tick(&mut self) {
        let Some(z) = self.zone() else { return };
        if !self.elapsed.is_multiple_of(ZONE_DAMAGE_EVERY) {
            return;
        }
        for i in 0..self.tanks.len() {
            if self.tanks[i].alive && !Self::in_zone(&z, self.tanks[i].center()) {
                let (x, y) = self.tanks[i].center();
                self.add_fx(FxKind::Hit, x, y);
                self.damage(i, None, UNIT);
            }
        }
    }

    // ------------------------------------------------------------ видимость

    /// Взгляд танка: клин вперёд и круг рядом, дальность зависит от класса.
    fn eye(&self, t: &Tank) -> Eye {
        let at = t.center();
        Eye { at, up: t.up, dir: t.dir, range: Eye::range(&self.map, at, t.class.stats().view) }
    }

    /// Предметы видны во все стороны, даже за углом: они ничего не выдают, а
    /// мелькание при каждом повороте только мешало бы.
    fn in_reach(eye: &Eye, x: i32, y: i32) -> bool {
        let (dx, dy, r) = (x - eye.at.0, y - eye.at.1, eye.range);
        dx * dx + dy * dy <= r * r
    }

    /// Общий ли у команд обзор: решает комната, потом карта.
    fn shared(&self) -> bool {
        self.mode.has_teams() && self.rules.vision.or(self.map.vision) != Some(Vision::Own)
    }

    fn flag_views(&self) -> Vec<FlagView> {
        let view = |f: &Flag| FlagView {
            team: f.team,
            x: f.pos.0 as i16,
            y: f.pos.1 as i16,
            home: f.at_home(),
            carrier: f.carrier,
        };
        self.flags.iter().map(view).collect()
    }

    fn point_views(&self) -> Vec<PointView> {
        self.points.iter().map(ControlPoint::view).collect()
    }

    fn posts(&self, team: Team) -> Vec<Post> {
        let (flags, points) = (self.flag_views(), self.point_views());
        Post::of(team, &flags, &points).collect()
    }

    /// Раз в такт: кого видит каждая команда глазами всех своих и с постов.
    fn spot(&mut self) {
        if !self.shared() {
            self.spotted = Default::default();
            return;
        }
        self.spotted = [Team::Red, Team::Blue].map(|team| {
            let crew: Vec<(&Tank, Eye)> =
                self.tanks.iter().filter(|t| t.alive && t.team == team).map(|t| (t, self.eye(t))).collect();
            let posts = self.posts(team);
            let open = |t: &Tank| {
                let (x, y) = t.center();
                posts.iter().any(|p| p.covers((x, y))) && !self.covert(t)
            };
            let seen = |t: &&Tank| open(t) || crew.iter().any(|(me, eye)| self.sees_with(me, eye, t));
            self.tanks.iter().filter(|t| t.alive && t.team != team).filter(seen).map(|t| t.id).collect()
        });
    }

    /// Прячется ли танк: в кустах или под невидимостью, пока не выстрелил.
    fn covert(&self, t: &Tank) -> bool {
        let (x, y) = t.center();
        t.reveal == 0 && (t.has(PickupKind::Ghost) || self.map.tile_at_px(x, y) == Tile::Bush)
    }

    /// Видит ли наблюдатель танк, сам или глазами команды. Ботов ограничивает то
    /// же правило.
    fn sees(&self, viewer: &Tank, t: &Tank) -> bool {
        self.team_sees(viewer, t) || self.sees_with(viewer, &self.eye(viewer), t)
    }

    fn team_sees(&self, viewer: &Tank, t: &Tank) -> bool {
        viewer.team.index().is_some_and(|k| self.spotted[k].contains(&t.id))
    }

    /// `eye` — чьими глазами смотрим: выбывший видит то же, что и тот, за кем
    /// он наблюдает.
    fn sees_with(&self, viewer: &Tank, eye: &Eye, t: &Tank) -> bool {
        if t.id == viewer.id || !t.enemy_of(viewer.id, viewer.team) {
            return true;
        }
        if viewer.alive && viewer.has(PickupKind::Radar) {
            return true;
        }
        let ((x, y), cam) = (t.center(), eye.at);
        if (x, y) == cam {
            return true; // за ним и наблюдаем
        }
        (!self.covert(t) || (x - cam.0).abs().max((y - cam.1).abs()) <= BUSH_SPOT)
            && eye.sees_tank(&self.map, (x, y), t.up)
    }

    /// Кадр для конкретного игрока: только то, что ему положено видеть.
    pub fn snapshot(&self, id: u32) -> Option<Snapshot> {
        let me = self.get(id)?;
        let mut eye = self.eye(me);
        if !me.alive && self.mode == Mode::Royale {
            // Выбывший смотрит за убийцей или за любым живым.
            let target = me
                .watching
                .and_then(|w| self.get(w))
                .filter(|t| t.alive)
                .or_else(|| self.tanks.iter().find(|t| t.alive));
            eye = target.map_or(eye, |t| self.eye(t));
        }
        let secs = |t: u32| t.div_ceil(SEC) as u8;
        let cam = eye.at;
        let (mut eyes, mut posts) = (vec![eye], vec![]);
        if self.shared() {
            let mates = self.tanks.iter().filter(|t| t.alive && t.team == me.team && t.id != id);
            eyes.extend(mates.map(|t| self.eye(t)));
            posts = self.posts(me.team);
        }
        let posted = |at| posts.iter().any(|p| p.covers(at));
        let near = |x: i32, y: i32| eyes.iter().any(|e| Self::in_reach(e, x, y)) || posted((x, y));
        let lit = |x: i32, y: i32| eyes.iter().any(|e| e.sees_any(&self.map, (x, y))) || posted((x, y));
        Some(Snapshot {
            tick: self.tick,
            phase: self.phase.clone(),
            time_left: self.timer.div_ceil(SEC) as u16,
            paused: secs(self.paused),
            score: self.score,
            alive: self.tanks.iter().filter(|t| t.alive).count() as u8,
            you: You {
                team: me.team,
                alive: me.alive,
                hp: me.hp,
                shield: me.shield > 0,
                class: me.class,
                next_class: me.next_class,
                effects: PickupKind::ALL
                    .into_iter()
                    .filter(|k| me.alive && me.has(*k))
                    .map(|k| (k, secs(me.effects[k as usize])))
                    .collect(),
                respawn_s: (!me.alive && me.respawn > 0).then(|| secs(me.respawn)),
                acc: me.acc,
                gun: GunView { left: me.gun.left, wait: (me.gun.wait(me.class) * 10).div_ceil(SEC) as u8 },
                blocks: me.kit.blocks,
                refill_s: me.kit.refill_s(self.mode, me.class),
                site: me.kit.progress().map(|((x, y), done)| ((x as u16, y as u16), done)),
                cam_x: cam.0 as i16,
                cam_y: cam.1 as i16,
                cam_dir: eye.dir,
                cam_up: eye.up,
                view: eye.range as i16,
                shared: self.shared(),
                slow_turn: self.rules.slow_turn,
            },
            tanks: self
                .tanks
                .iter()
                .filter(|t| t.alive && (self.team_sees(me, t) || self.sees_with(me, &eye, t)))
                .map(tank_view)
                .collect(),
            bullets: self.bullets.iter().filter(|b| lit(b.x, b.y)).map(bullet_view).collect(),
            pickups: self.pickups.iter().filter(|p| near(p.x, p.y)).map(pickup_view).collect(),
            flags: self.flag_views(),
            points: self.point_views(),
            zone: self.zone(),
            fx: self.fx.iter().filter(|f| lit(f.x as i32, f.y as i32)).copied().collect(),
        })
    }

    /// Снимок для наблюдателя: всё поле без тумана. Отдаётся с задержкой (см.
    /// `room.rs`), иначе игрок с вторым окном видел бы противников в реальном времени.
    pub fn watch_snapshot(&self) -> Option<Snapshot> {
        let anchor = self.tanks.iter().find(|t| t.alive).or(self.tanks.first())?.id;
        let mut s = self.snapshot(anchor)?;
        s.you.alive = false;
        s.you.site = None;
        s.tanks = self.tanks.iter().filter(|t| t.alive).map(tank_view).collect();
        s.bullets = self.bullets.iter().map(bullet_view).collect();
        s.pickups = self.pickups.iter().map(pickup_view).collect();
        s.fx = self.fx.to_vec();
        Some(s)
    }

    /// Строка ленты об этом событии; о метках, отказах и конце раунда —
    /// отдельные сообщения.
    pub fn feed(&self, e: &Event) -> Option<FeedEvent> {
        let name = |id: &u32| self.name(*id);
        Some(match e {
            Event::RoundStart => FeedEvent::RoundStart,
            Event::Kill { killer, victim } => {
                FeedEvent::Kill { killer: killer.as_ref().map(name), victim: name(victim) }
            }
            Event::FlagTaken { by, flag } => FeedEvent::FlagTaken { by: name(by), flag: *flag },
            Event::FlagDropped { flag } => FeedEvent::FlagDropped { flag: *flag },
            Event::FlagReturned { flag } => FeedEvent::FlagReturned { flag: *flag },
            Event::FlagCaptured { by, flag } => FeedEvent::FlagCaptured { by: name(by), flag: *flag },
            Event::PointTaken { by, point, team, .. } => {
                FeedEvent::PointTaken { by: name(by), point: *point, team: *team }
            }
            Event::PointLost { point, team } => FeedEvent::PointLost { point: *point, team: *team },
            Event::Call { .. } | Event::Denied { .. } | Event::RoundEnd { .. } => return None,
        })
    }

    pub fn now(&self) -> u32 {
        self.tick
    }

    /// Имя, номер и кадр каждого участника.
    pub fn views(&self) -> Vec<(String, u32, Snapshot)> {
        self.tanks.iter().filter_map(|t| Some((t.title(), t.id, self.snapshot(t.id)?))).collect()
    }

    /// Итоги; есть, когда бой закончен.
    pub fn report(&self) -> Option<Report> {
        let Phase::Finished(winner) = &self.phase else { return None };
        let royale = self.mode == Mode::Royale;
        let mut rows: Vec<ReportRow> = self
            .roster()
            .iter()
            .filter_map(|e| self.get(e.id))
            .filter(|t| t.in_round)
            .map(|t| ReportRow {
                name: t.title(),
                team: t.team,
                bot: t.bot.is_some(),
                kills: t.kills,
                deaths: t.deaths,
                shots: t.tally.shots,
                hits: t.tally.hits,
                dealt: t.tally.dealt,
                taken: t.tally.taken,
                picked: t.tally.picked,
                built: t.tally.built,
                captures: t.captures,
                assists: t.assists,
                fell: t.fell.filter(|_| royale),
            })
            .collect();
        if royale {
            // Чем дольше прожил, тем выше место.
            rows.sort_by_key(|r| std::cmp::Reverse(r.fell.unwrap_or(u16::MAX)));
        }
        let secs = (self.elapsed / SEC) as u16;
        Some(Report {
            mode: self.mode,
            map: self.map.data().name,
            winner: winner.clone(),
            score: self.score,
            secs,
            rows,
        })
    }

    pub fn roster(&self) -> Vec<RosterEntry> {
        let mut list: Vec<_> = self
            .tanks
            .iter()
            .map(|t| RosterEntry {
                id: t.id,
                name: t.title(),
                team: t.team,
                class: t.class,
                bot: t.bot.is_some(),
                alive: t.alive,
                kills: t.kills,
                deaths: t.deaths,
                captures: t.captures,
                assists: t.assists,
                away: t.away.is_some(),
            })
            .collect();
        list.sort_by_key(|e| (std::cmp::Reverse((2 * e.captures + e.assists, e.kills)), e.deaths));
        list
    }
}

#[cfg(test)]
#[path = "game_tests.rs"]
mod tests;
