//! Боты: характеры, роли и принятие решений.
//!
//! Бот управляет танком так же, как человек: направлением и огнём. Врагов он
//! видит только через [`Game::sees`], предметы — в радиусе своего обзора.
//! Положение флагов и зоны открыто всем игрокам, поэтому известно и ботам.

use super::*;

/// Что умеет бот на каждой сложности.
struct Ability {
    /// Шанс выстрела за такт, когда цель на мушке: 0.07 — это ~0.5 с на реакцию.
    fire: f64,
    /// Через сколько тактов бот заново оценивает обстановку.
    think: std::ops::Range<u32>,
    /// С какого расстояния замечает летящий в него снаряд; 0 — не уклоняется.
    dodge: i32,
    builds: bool,
}

fn ability(skill: Skill) -> Ability {
    match skill {
        Skill::Easy => Ability { fire: 0.045, think: 14..24, dodge: 0, builds: false },
        Skill::Normal => Ability { fire: 0.07, think: 8..14, dodge: 0, builds: true },
        Skill::Hard | Skill::Neuro => Ability { fire: 0.11, think: 6..10, dodge: 20, builds: true },
    }
}

/// Сколько тактов бот помнит, где видел врага.
const MEMORY: u32 = 4 * SEC;

/// Дальше этого за ремонтом не едут, в пикселях.
const PAD_WAY: i32 = 100;

/// Сколько живых в королевской битве считается концовкой.
const FINALE: usize = 3;

type Point = (i32, i32);

/// Характер закреплён за именем, поэтому игроки узнают ботов по повадкам.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Persona {
    /// Без особенностей; нужен для измерения баланса классов.
    #[default]
    Neutral,
    /// Лезет вплотную и не отступает.
    Brawler,
    /// Ждёт в кустах там, где далеко простреливается.
    Ambusher,
    /// Сначала бонусы, потом драка.
    Scavenger,
    /// Держится базы и товарищей.
    Guardian,
    /// Рвётся к флагу, не отвлекаясь на стычки.
    Runner,
    /// Бережёт себя: рано отступает и заранее уходит от зоны.
    Survivor,
    /// Выбирает раненых и добивает.
    Hunter,
}

pub(super) const ROSTER: [(&str, Persona); MAX_FILL as usize] = [
    ("Болт", Persona::Brawler),
    ("Гайка", Persona::Guardian),
    ("Шестерня", Persona::Runner),
    ("Поршень", Persona::Brawler),
    ("Клапан", Persona::Ambusher),
    ("Ржавый", Persona::Survivor),
    ("Дизель", Persona::Runner),
    ("Карбид", Persona::Ambusher),
    ("Магнит", Persona::Scavenger),
    ("Искра", Persona::Hunter),
    ("Гвоздь", Persona::Hunter),
    ("Заклёпка", Persona::Guardian),
    ("Кардан", Persona::Survivor),
    ("Бублик", Persona::Scavenger),
    ("Ротор", Persona::Runner),
    ("Домкрат", Persona::Guardian),
    ("Кувалда", Persona::Brawler),
    ("Сверло", Persona::Hunter),
    ("Фитиль", Persona::Ambusher),
    ("Муфта", Persona::Survivor),
    ("Кремень", Persona::Brawler),
    ("Тумблер", Persona::Scavenger),
    ("Вентиль", Persona::Guardian),
    ("Ртуть", Persona::Runner),
];

struct Traits {
    /// Ближе этой доли дальности (в процентах) бот не подъезжает.
    hold: i32,
    /// С таким HP и ниже — отход.
    retreat: u8,
    /// На каком расстоянии сворачивает за бонусом.
    loot: i32,
    /// Насколько годится в защитники базы.
    guard: u8,
    /// За сколько секунд уходит от зоны.
    zone_lead: u32,
}

impl Persona {
    fn traits(self) -> Traits {
        let t = |hold, retreat, loot, guard, zone_lead| Traits { hold, retreat, loot, guard, zone_lead };
        match self {
            Persona::Neutral => t(50, 0, 45, 3, 0),
            Persona::Brawler => t(30, 0, 25, 1, 5),
            Persona::Ambusher => t(85, 1, 30, 5, 12),
            Persona::Scavenger => t(50, 1, 70, 2, 10),
            Persona::Guardian => t(55, 1, 35, 6, 10),
            Persona::Runner => t(40, 0, 30, 0, 8),
            Persona::Survivor => t(75, 2, 50, 4, 20),
            Persona::Hunter => t(50, 1, 40, 2, 8),
        }
    }

    /// Любимый класс с учётом режима.
    pub(super) fn class(self, mode: Mode) -> Class {
        match (self, mode) {
            (Persona::Brawler, _) => Class::Assault,
            (Persona::Ambusher, _) => Class::Sniper,
            // Уйти с флагом и первым собрать бонусы помогает скорость.
            (Persona::Runner, Mode::Ctf | Mode::Royale | Mode::Control) => Class::Assault,
            (Persona::Scavenger, Mode::Royale | Mode::Ffa) => Class::Assault,
            // Подходы к базе и открытые поля удобнее держать издалека.
            (Persona::Guardian, Mode::Ctf) => Class::Sniper,
            (Persona::Guardian, Mode::Teams | Mode::Control) => Class::Mechanic,
            (Persona::Survivor, Mode::Royale | Mode::Teams) => Class::Sniper,
            _ => Class::Medium,
        }
    }
}

/// Чем бот занят сейчас; пересматривается при каждом обдумывании.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Role {
    #[default]
    Hunt,
    Ambush,
    Retreat,
    Loot,
    /// Держаться рядом с товарищем.
    Group,
    /// Уход от сужающейся зоны.
    Zone,
    /// Не ввязываться в бой без нужды.
    Avoid,
    /// Везёт чужой флаг.
    Carry,
    Attack,
    Defend,
    Escort,
    Intercept,
    /// Берёт контрольную точку.
    Capture,
    /// Едет по метке товарища.
    Answer,
}

#[derive(Default)]
pub(super) struct BotBrain {
    pub(super) persona: Persona,
    pub(super) skill: Skill,
    pub(super) role: Role,
    /// Враг, за которым бот охотится: по нему команда выбирает общую цель.
    pub(super) target: Option<u32>,
    goal: Option<Point>,
    think_at: u32,
    /// До этого такта ждём на месте (засада, оборона).
    rest_until: u32,
    /// Выбранная контрольная точка: по ней товарищи делят поле между собой.
    pub(super) post: Option<usize>,
    want: Option<Dir>,
    /// Где недавно видел врага и до какого такта об этом помнит.
    memory: Option<(Point, u32)>,
    /// Соседняя клетка, в которую едем: доехав, сразу выбираем следующую.
    step: Option<Point>,
    last_pos: Point,
    stuck: u32,
    wiggle: u32,
    /// Раньше этого такта о новом укреплении не думает.
    build_at: u32,
    /// Танком управляет нейросеть.
    pub(super) mind: Option<Box<neural::Mind>>,
    /// Без командира: нужно, чтобы измерить пользу от него.
    pub(super) alone: bool,
    /// Учитель: решает сам, а `mind` только наблюдает.
    pub(super) watched: bool,
}

impl BotBrain {
    pub(super) fn new(persona: Persona, skill: Skill) -> Self {
        let mut brain = Self { persona, ..Default::default() };
        brain.set_skill(skill);
        brain
    }

    /// Слушает командира. Лёгкие боты играют каждый за себя.
    pub(super) fn obeys(&self) -> bool {
        !self.alone && (self.neural() || self.skill != Skill::Easy)
    }

    /// Решает нейросеть, а не правила.
    pub(super) fn neural(&self) -> bool {
        self.mind.is_some() && !self.watched
    }

    pub(super) fn set_skill(&mut self, skill: Skill) {
        self.skill = skill;
        self.mind = (skill == Skill::Neuro).then(|| Box::new(neural::Mind::thinking()));
    }

    #[cfg(test)]
    pub(super) fn set_goal(&mut self, goal: Point) {
        self.goal = Some(goal);
    }

    #[cfg(feature = "gym")]
    pub(super) fn goal(&self) -> Option<Point> {
        self.goal
    }
}

/// Видимый боту враг.
struct Foe {
    id: u32,
    pos: Point,
    dist: i32,
    hp: i32,
}

fn tile_of((x, y): Point) -> Point {
    (x.div_euclid(TILE), y.div_euclid(TILE))
}

fn distance(a: Point, b: Point) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

impl Game {
    /// Свободное имя вместе с характером, по возможности — любящим этот класс.
    pub(super) fn pick_bot(&mut self, class: Option<Class>) -> (&'static str, Persona) {
        let taken = |name: &str| self.tanks.iter().any(|t| t.bot.is_some() && t.name == name);
        let mut free: Vec<_> = ROSTER.into_iter().filter(|(name, _)| !taken(name)).collect();
        let suits = |p: &Persona| class.is_none_or(|c| p.class(self.mode) == c);
        if free.iter().any(|(_, p)| suits(p)) {
            free.retain(|(_, p)| suits(p));
        }
        free.choose(&mut self.rng).copied().unwrap_or(("Бот", Persona::Neutral))
    }

    pub(super) fn bot_think(&mut self, i: usize) {
        if !self.tanks[i].alive {
            return;
        }
        if self.tanks[i].kit.site.is_some() {
            return; // занят стройкой
        }
        let Some(mut brain) = self.tanks[i].bot.take() else { return };
        let (want, fire) = match brain.mind.as_ref().filter(|_| !brain.watched) {
            Some(_) => self.neuro_think(i, &mut brain),
            None => self.bot_decide(i, &mut brain),
        };
        // Механику целиться не нужно: бьёт и чинит всех, кто рядом.
        let near = self.tanks[i].class == Class::Mechanic && self.zap_targets(i) != (None, None);
        let fire = fire || near && self.rng.gen_bool(ability(brain.skill).fire);
        let t = &mut self.tanks[i];
        (t.want, t.fire) = (want, fire);
        t.bot = Some(brain);
    }

    fn bot_decide(&mut self, i: usize, brain: &mut BotBrain) -> (Option<Dir>, bool) {
        let me = &self.tanks[i];
        let (id, team, pos, center, up) = (me.id, me.team, (me.x, me.y), me.center(), me.up);
        let range = me.class.stats().range;
        let ability = ability(brain.skill);
        if let Some(away) = self.bot_dodge(me, ability.dodge) {
            return (Some(away), false);
        }

        // Враг на линии огня. Намеченная цель важнее чуть более близкой.
        let shot = self
            .tanks
            .iter()
            .filter(|t| t.alive && t.enemy_of(id, team) && self.sees(me, t))
            .filter_map(|t| self.line_of_fire(me, t).map(|(dir, dist)| (dir, dist, t.id)))
            .filter(|(_, dist, _)| *dist <= range)
            .min_by_key(|(_, dist, t)| dist - if brain.target == Some(*t) { 15 } else { 0 });
        if let Some(dir) = self.bot_shelter(i, brain).filter(|_| ability.builds) {
            if self.tanks[i].dir == dir {
                self.tanks[i].kit.asked = true;
                brain.build_at = self.tick + self.rng.gen_range(5 * SEC..9 * SEC);
                return (None, false);
            }
            return (Some(dir), false);
        }
        let me = &self.tanks[i];

        let mut fire = false;
        if let Some((dir, dist, _)) = shot {
            let facing = me.dir == dir;
            // С флагом, при отходе и в рывке к базе не останавливаемся:
            // стреляем, только если враг оказался прямо по курсу.
            let moving = matches!(brain.role, Role::Carry | Role::Retreat)
                || (brain.role == Role::Attack && brain.persona == Persona::Runner);
            // Очередь не обрываем: реакция нужна только на первый выстрел.
            let spray = me.class == Class::Assault && me.gun.idle <= 2 * me.class.stats().cooldown;
            fire = facing && self.rng.gen_bool(if spray { ability.fire.sqrt().sqrt() } else { ability.fire });
            if !moving {
                // Из круга точки за врагом не гонимся.
                let holding = brain.post.is_some_and(|p| self.points[p].covers(center));
                let chase = !holding && !matches!(brain.role, Role::Ambush | Role::Defend | Role::Avoid);
                let far = dist > range * brain.persona.traits().hold / 100;
                return ((!facing || (chase && far)).then_some(dir), fire);
            }
        }

        // Подбили сзади или сбоку, а стрелка не видно — оборачиваемся.
        if let Some(dir) = self.tanks[i].struck.take() {
            if shot.is_none() && self.tanks[i].dir != dir && brain.role != Role::Carry {
                return (Some(dir), false);
            }
        }

        if let Some(away) = self.make_way(&self.tanks[i]) {
            brain.step = None;
            return (Some(away), fire);
        }

        // Застряли (например, упёрлись в другой танк) — дёргаемся вбок.
        let idle = pos == brain.last_pos && brain.want.is_some();
        brain.stuck = if idle { brain.stuck + 1 } else { 0 };
        brain.last_pos = pos;
        if brain.wiggle > 0 {
            brain.wiggle -= 1;
            return (brain.want, fire);
        }
        if brain.stuck > SEC * 3 / 2 {
            (brain.stuck, brain.goal) = (0, None);
            brain.wiggle = self.rng.gen_range(5..15);
            brain.want = Some(Dir::ALL[self.rng.gen_range(0..4)]);
            return (brain.want, self.tanks[i].has_spare_shots());
        }

        let here = tile_of(center);
        // Доехали до клетки — или портал унёс нас совсем в другое место.
        let mut plan_step = brain.step.is_some_and(|s| s == here || distance(s, here) > 2);
        if self.tick >= brain.think_at {
            brain.think_at = self.tick + self.rng.gen_range(ability.think);
            if brain.goal == Some(here) {
                brain.goal = None;
                if matches!(brain.role, Role::Ambush | Role::Defend) {
                    brain.rest_until = self.tick + self.rng.gen_range(3 * SEC..7 * SEC);
                }
                if brain.role == Role::Capture {
                    brain.rest_until = self.tick + self.rng.gen_range(SEC..3 * SEC);
                }
            }
            let role = (brain.role, brain.post);
            let goal = self.bot_plan(i, brain);
            // Пока засада никем не потревожена — стоим.
            let resting =
                self.tick < brain.rest_until && (brain.role, brain.post) == role && brain.target.is_none();
            brain.goal = if resting { None } else { goal };
            plan_step = true;
        }
        if plan_step {
            let busy = self.parked_mates(&self.tanks[i]);
            brain.step = brain.goal.and_then(|g| self.map.next_step_around(here, up, g, &busy));
            brain.want = brain
                .step
                .and_then(|(nx, ny)| Dir::ALL.into_iter().find(|d| d.delta() == (nx - here.0, ny - here.1)));
        }
        let Some(d) = brain.want else { return (None, fire) };
        let (dx, dy) = d.delta();
        let ahead = self.map.tile(here.0 + dx, here.1 + dy);
        let brick = matches!(ahead, Tile::Brick | Tile::CrackedBrick | Tile::Heavy);
        (Some(d), fire || (brick && self.tanks[i].dir == d && self.tanks[i].has_spare_shots()))
    }

    /// Куда отъехать от летящего снаряда. Пока пушка готова, выгоднее ответить.
    pub(super) fn bot_dodge(&self, me: &Tank, notice: i32) -> Option<Dir> {
        if notice == 0 || me.ready_in() <= 3 || me.shield > 0 || me.protection > 0 {
            return None;
        }
        let (cx, cy) = me.center();
        let eye = self.eye(me);
        let mut threats: Vec<_> = self
            .bullets
            .iter()
            .filter(|b| me.enemy_of(b.owner, b.team) && eye.sees_any(&self.map, (b.x, b.y)))
            .filter_map(|b| {
                let (dx, dy) = b.dir.delta();
                let (x, y) = (cx - b.x, cy - b.y);
                let (along, aside) = (x * dx + y * dy, x * dy.abs() + y * dx.abs());
                let coming = along > 0 && along <= notice.min(b.range) && aside.abs() <= TANK / 2;
                coming.then_some((along, aside, b.dir))
            })
            .collect();
        threats.sort_by_key(|(along, ..)| *along);
        let (_, aside, dir) = threats.first()?;
        let mut sides = match dir {
            Dir::Left | Dir::Right => [Dir::Up, Dir::Down],
            _ => [Dir::Left, Dir::Right],
        };
        // Снаряд ближе к одному краю танка: в другую сторону уйти быстрее.
        if *aside > 0 {
            sides.reverse();
        }
        sides.into_iter().find(|d| {
            let (dx, dy) = d.delta();
            (1..=TANK / 2 + 1)
                .all(|k| self.map.climb((me.x, me.y), me.up, (me.x + dx * k, me.y + dy * k)).is_some())
        })
    }

    /// Стоит ли поставить блок и с какой стороны: от погони при отходе или
    /// на посту, пока врагов не видно. Под огнём боты не строят: замеры
    /// показали, что секунда на месте обходится дороже укрытия.
    fn bot_shelter(&self, i: usize, brain: &BotBrain) -> Option<Dir> {
        let me = &self.tanks[i];
        if self.tick < brain.build_at || me.kit.blocks == 0 {
            return None;
        }
        let mut foes = self
            .tanks
            .iter()
            .filter(|t| t.alive && t.enemy_of(me.id, me.team) && self.sees(me, t))
            .peekable();
        let dir = match brain.role {
            Role::Retreat | Role::Avoid => {
                let chasers = foes.filter_map(|t| self.line_of_fire(me, t));
                chasers.filter(|(_, dist)| *dist > 4 * TILE).min_by_key(|(_, dist)| *dist)?.0
            }
            Role::Ambush | Role::Defend if brain.goal.is_none() && foes.peek().is_none() => me.dir,
            _ => return None,
        };
        self.build_refusal(i, me.cell_ahead(dir)).is_none().then_some(dir)
    }

    /// Направление и дистанция, если по цели можно попасть с места.
    pub(super) fn line_of_fire(&self, me: &Tank, t: &Tank) -> Option<(Dir, i32)> {
        let (cx, cy) = me.center();
        let (tx, ty) = t.center();
        let (dx, dy) = (tx - cx, ty - cy);
        let (dir, dist) = if dx.abs() <= 2 {
            (if dy < 0 { Dir::Up } else { Dir::Down }, dy.abs())
        } else if dy.abs() <= 2 {
            (if dx < 0 { Dir::Left } else { Dir::Right }, dx.abs())
        } else {
            return None;
        };
        let (sx, sy) = dir.delta();
        let cell = |k: i32| ((cx + sx * k).div_euclid(TILE), (cy + sy * k).div_euclid(TILE));
        // Бочка рядом с целью — не помеха, а подарок.
        let clear = |c: (i32, i32), k: i32| match self.map.tile(c.0, c.1) {
            Tile::Steel => false,
            Tile::Barrel => dist - k <= terrain::BLAST - 2,
            _ => true,
        };
        let mut flight = Flight::new((cx, cy), me.up);
        let reaches =
            (1..=dist).all(|k| flight.enter(&self.map, (cx + sx * k, cy + sy * k)) && clear(cell(k), k));
        (reaches && flight.hits(&self.map, t.up)).then_some((dir, dist))
    }

    // ------------------------------------------------------------ выбор роли и цели

    /// Обновляет роль и цель бота, возвращает клетку, куда ехать.
    fn bot_plan(&mut self, i: usize, brain: &mut BotBrain) -> Option<Point> {
        let persona = brain.persona;
        let traits = persona.traits();
        let me = &self.tanks[i];
        let (center, hp, max_hp) = (me.center(), me.health(), me.class.stats().hp / UNIT);
        let foes = self.visible_foes(me);
        let target = self.choose_target(me, persona, &foes);
        brain.target = target.map(|f| f.id);
        // Враг скрылся за углом — ещё немного помним, где он был.
        if let Some(f) = target {
            brain.memory = Some((tile_of(f.pos), self.tick + MEMORY));
        }
        let fresh = |m: &(Point, u32)| self.tick < m.1 && m.0 != tile_of(center);
        brain.memory = brain.memory.filter(fresh);
        let prey = brain.memory.map(|m| m.0);
        let finale = self.tanks.iter().filter(|t| t.alive).count() <= FINALE;

        if let Some(goal) = self.zone_escape(center, traits.zone_lead) {
            brain.role = Role::Zone;
            return Some(goal);
        }
        if let Some(goal) = self.answer_call(i, brain) {
            (brain.role, brain.post) = (Role::Answer, None);
            return Some(goal);
        }
        if let Some(goal) = self.patient(i) {
            (brain.role, brain.post) = (Role::Escort, None);
            return Some(goal);
        }
        if self.flags.len() == 2 && self.is_playing() {
            brain.role = self.ctf_role(i, persona);
            return self.ctf_goal(i, brain, &foes, prey);
        }
        if !self.points.is_empty() && self.is_playing() {
            let order = self.ordered_post(&self.tanks[i]).filter(|_| brain.obeys());
            (brain.role, brain.post) = match order {
                Some(k) => (self.post_role(k, &self.tanks[i]), Some(k)),
                None => self.control_post(i, brain),
            };
            return self.control_goal(i, brain, &foes);
        }
        brain.post = None;

        // Побитый бот ищет ремонт, а если его теснят — уходит.
        let fragile = hp <= traits.retreat && hp < max_hp && !(self.mode == Mode::Royale && finale);
        if fragile {
            if let Some(p) = self.nearest_loot(i, i32::MAX, true) {
                brain.role = Role::Retreat;
                return Some(p);
            }
            // Уходя, врага не видишь — но помнишь, откуда уходишь.
            let mut from: Vec<Point> = foes.iter().map(|f| tile_of(f.pos)).collect();
            if from.is_empty() {
                from.extend(prey);
            }
            if !from.is_empty() {
                let keep = brain.goal.filter(|_| brain.role == Role::Retreat);
                brain.role = Role::Retreat;
                return keep.or_else(|| self.flee_goal(center, &from));
            }
        }
        let early = self.mode == Mode::Royale && self.elapsed < ZONE_DELAY + ZONE_SHRINK / 3;
        let radius = if early { traits.loot * 2 } else { traits.loot };
        if let Some(p) = self.nearest_loot(i, radius, false) {
            brain.role = Role::Loot;
            return Some(p);
        }

        match (self.mode, persona) {
            (Mode::Teams, p) if p != Persona::Neutral => {
                if prey.is_some() {
                    brain.role = Role::Hunt;
                    return prey;
                }
                // Свои заметили врага неподалёку — окружаем вместе.
                let told = self.reported_foe(&self.tanks[i], 24).filter(|_| brain.obeys());
                if told.is_some() {
                    brain.role = Role::Hunt;
                    return told;
                }
                if let Some(goal) = self.group_goal(i, persona) {
                    brain.role = Role::Group;
                    return Some(goal);
                }
            }
            (Mode::Royale, p) if !finale && !matches!(p, Persona::Neutral | Persona::Brawler) => {
                // До концовки нападаем только на того, кто слабее.
                let weak = target.is_some_and(|f| f.hp < hp as i32);
                brain.role = if weak { Role::Hunt } else { Role::Avoid };
                if weak {
                    return prey;
                }
                if matches!(p, Persona::Ambusher | Persona::Survivor) {
                    brain.role = Role::Ambush;
                    let keep = brain.goal;
                    return keep.or_else(|| self.cover_goal(tile_of(center), 12));
                }
                return self.wander(brain.goal);
            }
            (mode, Persona::Ambusher) if prey.is_none() && !(finale && mode == Mode::Royale) => {
                // Новое место — в стороне от прежнего.
                brain.role = Role::Ambush;
                let keep = brain.goal;
                return keep.or_else(|| self.cover_goal(tile_of(center), 16));
            }
            _ => {}
        }
        brain.role = Role::Hunt;
        prey.or_else(|| self.wander(brain.goal))
    }

    /// Побитый товарищ неподалёку, к которому механику стоит подъехать.
    fn patient(&self, i: usize) -> Option<Point> {
        let me = &self.tanks[i];
        let carrying = self.flags.iter().any(|f| f.carrier == Some(me.id));
        if me.class != Class::Mechanic || me.team == Team::Solo || carrying {
            return None;
        }
        let hurt =
            |t: &&Tank| t.alive && t.id != me.id && t.team == me.team && t.hp * 3 <= t.class.stats().hp * 2;
        let far = |t: &Tank| distance(me.center(), t.center());
        // С точки ради раненого далеко не уезжаем.
        let reach = if self.mode == Mode::Control { 6 } else { 15 };
        let mate =
            self.tanks.iter().filter(hurt).min_by_key(|t| far(t)).filter(|t| far(t) <= reach * TILE)?;
        Some(tile_of(mate.center()))
    }

    fn visible_foes(&self, me: &Tank) -> Vec<Foe> {
        let center = me.center();
        self.tanks
            .iter()
            .filter(|t| t.alive && t.enemy_of(me.id, me.team) && self.sees(me, t))
            .map(|t| Foe {
                id: t.id,
                pos: t.center(),
                dist: distance(center, t.center()),
                hp: t.health() as i32,
            })
            .collect()
    }

    fn choose_target<'a>(&self, me: &Tank, persona: Persona, foes: &'a [Foe]) -> Option<&'a Foe> {
        foes.iter().min_by_key(|f| {
            if persona == Persona::Neutral {
                return f.dist;
            }
            let wounded = if persona == Persona::Hunter { 25 } else { 6 };
            // Команда сосредоточивает огонь на одной цели.
            let mates = self.tanks.iter().filter(|t| {
                let same = t.bot.as_ref().is_some_and(|b| b.target == Some(f.id));
                me.team != Team::Solo && t.alive && t.id != me.id && t.team == me.team && same
            });
            f.dist + f.hp * wounded - 20 * mates.count().min(2) as i32
        })
    }

    /// Ближайший полезный предмет в поле зрения.
    pub(super) fn nearest_loot(&self, i: usize, radius: i32, repair_only: bool) -> Option<Point> {
        let me = &self.tanks[i];
        let c = me.center();
        let eye = self.eye(me);
        let loot = self
            .pickups
            .iter()
            .filter(|p| me.wants(p.kind) && (!repair_only || p.kind == PickupKind::Repair))
            .filter(|p| Self::in_reach(&eye, p.x, p.y) && distance(c, (p.x, p.y)) < radius)
            .map(|p| (p.x, p.y));
        // Побитому годится и ремонтная клетка: карту знают все.
        let pads = self.map.tiles.iter().enumerate().filter(|(_, t)| repair_only && **t == Tile::Repair);
        let pads = pads.map(|(at, _)| (at as i32 % self.map.w, at as i32 / self.map.w));
        let pads = pads.filter(|(x, y)| self.map.reachable(*x, *y));
        let pads = pads.map(|(x, y)| (x * TILE + TILE / 2, y * TILE + TILE / 2));
        let pads = pads.filter(|p| distance(c, *p) < radius.min(PAD_WAY));
        loot.chain(pads).min_by_key(|p| distance(c, *p)).map(tile_of)
    }

    /// Куда ехать, если через `lead` секунд здесь будет опасно.
    fn zone_escape(&self, c: Point, lead: u32) -> Option<Point> {
        let z = self.zone_at(self.elapsed + lead * SEC)?;
        let safe = Zone { x0: z.x0 + 12, y0: z.y0 + 12, x1: z.x1 - 12, y1: z.y1 - 12 };
        if Self::in_zone(&safe, c) {
            return None;
        }
        // Пока зона велика — в её ближайший край, а не толпой в центр.
        if safe.x1 - safe.x0 > 30 && safe.y1 - safe.y0 > 30 {
            let edge = |v: i32, a: i16, b: i16| v.clamp(a as i32 + 8, b as i32 - 8);
            let t = tile_of((edge(c.0, safe.x0, safe.x1), edge(c.1, safe.y0, safe.y1)));
            if self.map.reachable(t.0, t.1) {
                return Some(t);
            }
        }
        Some(tile_of(self.zone_center))
    }

    // ------------------------------------------------------------ захват флага

    /// Роли пересчитываются по живым ботам команды: погиб защитник — встанет
    /// другой, унесли флаг — ближайшие бросятся вдогонку.
    fn ctf_role(&self, i: usize, persona: Persona) -> Role {
        let me = &self.tanks[i];
        let own = me.team.index().unwrap_or(0);
        let (mine, theirs) = (&self.flags[own], &self.flags[1 - own]);
        if theirs.carrier == Some(me.id) {
            return Role::Carry;
        }
        // Мозг думающего бота временно вынут из танка, поэтому свой характер
        // подставляем отдельно.
        let squad: Vec<(&Tank, Persona)> = self
            .tanks
            .iter()
            .filter(|t| t.alive && t.team == me.team && theirs.carrier != Some(t.id))
            .filter_map(|t| match &t.bot {
                Some(b) => Some((t, b.persona)),
                None if t.id == me.id => Some((t, persona)),
                None => None,
            })
            .collect();
        let rank = |key: &dyn Fn(&Tank, Persona) -> i32| {
            let mine = (key(me, persona), me.id);
            squad.iter().filter(|(t, p)| (key(t, *p), t.id) < mine).count()
        };
        if !mine.at_home() {
            let chasers = squad.len().div_ceil(2);
            if rank(&|t, _| distance(t.center(), mine.pos)) < chasers {
                return Role::Intercept;
            }
        } else if squad.len() >= 2 {
            let guards = 1 + squad.len() / 6;
            if rank(&|_, p| -(p.traits().guard as i32)) < guards {
                return Role::Defend;
            }
        }
        if theirs.carrier.is_some() {
            Role::Escort
        } else {
            Role::Attack
        }
    }

    fn ctf_goal(&mut self, i: usize, brain: &BotBrain, foes: &[Foe], prey: Option<Point>) -> Option<Point> {
        let me = &self.tanks[i];
        let c = me.center();
        let own = me.team.index().unwrap_or(0);
        let (mine, theirs) = (&self.flags[own], &self.flags[1 - own]);
        let (home, enemy_home) = (mine.home, theirs.home);
        if brain.role != Role::Carry {
            // Ремонт и бонусы — только по пути.
            let hurt = me.health() <= brain.persona.traits().retreat;
            if let Some(p) = self.nearest_loot(i, if hurt { 60 } else { 20 }, hurt) {
                return Some(p);
            }
        }
        match brain.role {
            Role::Carry => Some(tile_of(home)),
            Role::Intercept => {
                // Кто ближе к чужой базе, чем похититель, перекрывает дорогу.
                let ahead = distance(c, enemy_home) < distance(mine.pos, enemy_home);
                Some(tile_of(if mine.carrier.is_some() && ahead { enemy_home } else { mine.pos }))
            }
            Role::Escort => {
                // Едем впереди флагоносца, но базу не занимаем: ему там сдавать.
                if distance(c, theirs.pos) > 30 && distance(theirs.pos, home) > 8 * TILE {
                    return Some(tile_of(theirs.pos));
                }
                let around = |g: &Point| (3..=9).contains(&distance(*g, tile_of(home)));
                brain.goal.filter(around).or_else(|| self.guard_spot(tile_of(home)))
            }
            Role::Defend => {
                if foes.iter().any(|f| Some(f.id) == brain.target && distance(f.pos, home) < 80) {
                    return prey;
                }
                let post = |g: &Point| (2..=14).contains(&distance(*g, tile_of(home)));
                brain.goal.filter(post).or_else(|| self.guard_spot(tile_of(home)))
            }
            _ => Some(tile_of(theirs.pos)),
        }
    }

    // ------------------------------------------------------------ захват точек

    /// Какую точку выбрать и зачем. Каждый решает сам, но учитывает выбор
    /// товарищей: чем больше их на точке, тем менее она привлекательна.
    fn control_post(&self, i: usize, brain: &BotBrain) -> (Role, Option<usize>) {
        let me = &self.tanks[i];
        let (c, own, persona) = (me.center(), me.team.index(), brain.persona);
        let mates = || self.tanks.iter().filter(|t| t.alive && t.id != me.id && t.team == me.team);
        // Вся команда на одной точке — проигранные остальные.
        let limit = (mates().count() + 1).div_ceil(2).max(1);
        let choice = self.points.iter().enumerate().min_by_key(|(n, p)| {
            // Человек «занимает» точку, если стоит в её круге.
            let crowd = mates()
                .filter(|t| t.bot.as_ref().map_or_else(|| p.covers(t.center()), |b| b.post == Some(*n)))
                .count();
            let far = distance(c, p.center()) / TILE;
            let ours = p.owner == own;
            let mut cost = match (ours, p.shaken()) {
                // Нашу точку отбирают — на помощь.
                (true, true) => far - 12 + 6 * crowd as i32,
                // Спокойную точку стережёт один, и лишь тот, кому это по душе.
                (true, false) => {
                    let keen = persona.traits().guard as i32;
                    far + 34 - 5 * keen + 40 * crowd as i32
                }
                (false, _) => far + 9 * crowd as i32,
            };
            cost += match persona {
                // Флагоносец едет к дальним точкам охотнее, чем в оборону.
                Persona::Runner if !ours => -far / 2,
                Persona::Brawler if p.contested => -12,
                Persona::Hunter if p.contested => -8,
                Persona::Survivor if p.contested && !ours => 10,
                _ => 0,
            };
            if crowd >= limit {
                cost += 60;
            }
            if brain.post == Some(*n) {
                cost -= 8;
            }
            (cost, (me.id as usize + n) % self.points.len())
        });
        choice.map_or((Role::Hunt, None), |(n, _)| (self.post_role(n, me), Some(n)))
    }

    /// Что делать на точке `k`.
    fn post_role(&self, k: usize, me: &Tank) -> Role {
        let p = &self.points[k];
        match (p.owner == me.team.index(), p.shaken()) {
            (true, true) => Role::Intercept,
            (true, false) => Role::Defend,
            _ => Role::Capture,
        }
    }

    fn control_goal(&mut self, i: usize, brain: &BotBrain, foes: &[Foe]) -> Option<Point> {
        let up = self.rng.gen();
        let me = &self.tanks[i];
        let c = me.center();
        let point = &self.points[brain.post?];
        let (inside, contested, spot) = (point.covers(c), point.contested, point.center());
        let middle = point.middle(up);
        let traits = brain.persona.traits();
        let hurt = me.health() <= traits.retreat;
        if !inside || hurt {
            let radius = if hurt { 60 } else { traits.loot / 2 };
            if let Some(p) = self.nearest_loot(i, radius, hurt) {
                return Some(p);
            }
        }
        // Врага в самом круге выбиваем, за остальными не гоняемся.
        let reach = if matches!(brain.persona, Persona::Brawler | Persona::Hunter) { 45 } else { 25 };
        let foe = foes.iter().filter(|f| distance(f.pos, spot) < reach).min_by_key(|f| f.dist);
        if let (Some(f), true) = (foe, brain.role != Role::Capture || contested) {
            return Some(tile_of(f.pos));
        }
        let covered = |g: &Self, (x, y): Point| {
            let center = (x * TILE + TILE / 2, y * TILE + TILE / 2);
            brain.post.is_some_and(|p| g.points[p].covers(center))
        };
        // Точка спорная, а врага не видно: ищем его, объезжая круг.
        let keep = brain.goal.filter(|g| covered(self, *g));
        if keep.is_some() {
            return keep;
        }
        if brain.role == Role::Defend {
            let post = |g: &Point| distance(*g, middle) <= 10;
            return brain.goal.filter(post).or_else(|| self.cover_goal(middle, 5));
        }
        self.best_spot(middle, 3, 24, |g, p| {
            let bush = if g.map.tile(p.0, p.1) == Tile::Bush { 2 } else { 0 };
            if covered(g, p) {
                10 + bush
            } else {
                0
            }
        })
        .or(Some(middle))
    }

    // ------------------------------------------------------------ места

    /// К кому присоединиться. Вожаки (боец и флагоносец, а если их нет —
    /// старший бот) сами ищут врага, остальные держатся ближайшего вожака.
    fn group_goal(&self, i: usize, persona: Persona) -> Option<Point> {
        let me = &self.tanks[i];
        let c = me.center();
        let leads = |p: Persona| matches!(p, Persona::Brawler | Persona::Runner);
        if leads(persona) {
            return None;
        }
        let mates = || self.tanks.iter().filter(|t| t.alive && t.id != me.id && t.team == me.team);
        let leader = mates()
            .filter(|t| t.bot.as_ref().is_none_or(|b| leads(b.persona)))
            .min_by_key(|t| distance(c, t.center()))
            .or_else(|| mates().min_by_key(|t| t.id).filter(|t| t.id < me.id))?;
        // Рядом с вожаком едем туда же, куда он, — строем, а не в него.
        let shared = leader.bot.as_ref().and_then(|b| b.goal);
        match shared {
            Some(goal) if distance(c, leader.center()) < 25 => Some(goal),
            _ => Some(tile_of(leader.center())),
        }
    }

    /// Прежняя цель, а если её нет — случайное место (в битве — внутри зоны).
    fn wander(&mut self, current: Option<Point>) -> Option<Point> {
        if current.is_some() {
            return current;
        }
        let zone = self.zone_at(self.elapsed + 10 * SEC);
        for _ in 0..20 {
            let (x, y) = (self.rng.gen_range(0..self.map.w), self.rng.gen_range(0..self.map.h));
            let safe = zone.is_none_or(|z| Self::in_zone(&z, (x * TILE, y * TILE)));
            if safe && self.map.reachable(x, y) {
                return Some((x, y));
            }
        }
        zone.map(|_| tile_of(self.zone_center))
    }

    /// Лучшая из `n` случайных клеток вокруг точки.
    fn best_spot(
        &mut self,
        (x, y): Point,
        r: i32,
        n: usize,
        score: impl Fn(&Self, Point) -> i32,
    ) -> Option<Point> {
        let tries: Vec<Point> =
            (0..n).map(|_| (x + self.rng.gen_range(-r..=r), y + self.rng.gen_range(-r..=r))).collect();
        tries.into_iter().filter(|p| self.map.reachable(p.0, p.1)).max_by_key(|p| score(self, *p))
    }

    /// Место у базы, но не на ней: флагоносцу нужно подъехать.
    fn guard_spot(&mut self, home: Point) -> Option<Point> {
        let spots: Vec<Point> = (0..6).filter_map(|_| self.cover_goal(home, 5)).collect();
        spots.into_iter().find(|p| distance(*p, home) >= 3)
    }

    /// Место для засады: кусты с хорошим обстрелом.
    fn cover_goal(&mut self, around: Point, r: i32) -> Option<Point> {
        self.best_spot(around, r, 24, |g, (x, y)| {
            let bush = if g.map.tile(x, y) == Tile::Bush { 25 } else { 0 };
            let open: i32 = Dir::ALL
                .iter()
                .map(|d| {
                    let (dx, dy) = d.delta();
                    (1..=16).take_while(|k| !g.map.tile(x + dx * k, y + dy * k).blocks_bullet()).count()
                        as i32
                })
                .sum();
            bush + open
        })
    }

    /// Куда отступить: подальше от всех видимых врагов, лучше в кусты.
    fn flee_goal(&mut self, c: Point, from: &[Point]) -> Option<Point> {
        self.best_spot(tile_of(c), 12, 16, |g, (x, y)| {
            let away = from.iter().map(|f| distance(*f, (x, y)) * TILE).min().unwrap_or(0);
            away + if g.map.tile(x, y) == Tile::Bush { 20 } else { 0 }
        })
    }
}
