//! Общий протокол клиента и сервера.
//!
//! Главное правило: клиент сообщает только *намерения* («хочу ехать вверх»,
//! «жму огонь»). В [`ClientMsg`] нет ни координат, ни здоровья, ни попаданий,
//! поэтому подделать их нельзя в принципе.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io;

pub mod crypto;
pub mod demo;
mod mapfile;
pub mod motion;
pub mod sight;
pub use mapfile::*;

pub const VERSION: u16 = 20;
pub const DEFAULT_PORT: u16 = 7878;
pub const TICK_RATE: u32 = 30;

/// Размер клетки карты и танка в «пикселях» игрового мира.
pub const TILE: i32 = 5;
pub const TANK: i32 = 5;

/// Крупная единица прочности и урона: одно попадание гаубицы, три пули.
pub const UNIT: u8 = 3;
/// Радиус взрыва снаряда гаубицы в пикселях: чуть больше клетки от центра танка.
pub const SPLASH: i32 = 7;

/// Предел кадра от клиента: самое крупное сообщение — своя карта.
pub const MAX_CLIENT_FRAME: usize = 24 * 1024;
pub const MAX_CHAT: usize = 120;
pub const MIN_NAME: usize = 2;
pub const MAX_NAME: usize = 12;
/// Имя вместе с припиской бота: «[BOT] » или «[AI] ».
pub const MAX_TITLE: usize = MAX_NAME + 6;
pub const MAX_ROOM_NAME: usize = 20;
pub const MAX_FILL: u8 = 24;
/// Больше танков в одном бою не бывает: на каждого сервер считает свой кадр.
pub const MAX_SEATS: u8 = 32;
/// Сколько игроков сервер перечисляет в списке подключённых.
pub const MAX_ONLINE: usize = 50;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    pub const ALL: [Dir; 4] = [Dir::Up, Dir::Down, Dir::Left, Dir::Right];

    pub fn back(self) -> Dir {
        match self {
            Dir::Up => Dir::Down,
            Dir::Down => Dir::Up,
            Dir::Left => Dir::Right,
            Dir::Right => Dir::Left,
        }
    }

    pub fn delta(self) -> (i32, i32) {
        match self {
            Dir::Up => (0, -1),
            Dir::Down => (0, 1),
            Dir::Left => (-1, 0),
            Dir::Right => (1, 0),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Все против всех.
    Ffa,
    /// Команда на команду.
    Teams,
    /// Захват флага.
    Ctf,
    /// Королевская битва.
    Control,
    Royale,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Ffa, Mode::Teams, Mode::Ctf, Mode::Control, Mode::Royale];

    pub fn title(self) -> &'static str {
        match self {
            Mode::Ffa => "Все против всех",
            Mode::Teams => "Команда на команду",
            Mode::Ctf => "Захват флага",
            Mode::Control => "Захват точек",
            Mode::Royale => "Королевская битва",
        }
    }

    pub fn has_teams(self) -> bool {
        matches!(self, Mode::Teams | Mode::Ctf | Mode::Control)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Team {
    #[default]
    Solo,
    Red,
    Blue,
}

impl Team {
    /// Индекс в массивах счёта и флагов.
    pub fn index(self) -> Option<usize> {
        match self {
            Team::Solo => None,
            Team::Red => Some(0),
            Team::Blue => Some(1),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tile {
    Floor,
    Brick,
    CrackedBrick,
    Steel,
    Water,
    Bush,
    /// По дороге быстрее, по грязи медленнее.
    Road,
    Mud,
    /// Соединяет низину с высотой.
    Ramp,
    /// Взрывается от попадания.
    Barrel,
    /// Чинит стоящий танк.
    Repair,
    /// Парные порталы: заехал в один — выехал из другого.
    PortalA,
    PortalB,
    PortalC,
    /// Два проезда друг над другом. Мост стоит над низиной, туннель проложен
    /// под высотой; правила у них одни.
    Bridge,
    Tunnel,
    /// Кирпич, который механик усилил вторым блоком.
    Heavy,
}

impl Tile {
    pub fn blocks_tank(self) -> bool {
        self.blocks_bullet() || self == Tile::Water
    }
    pub fn blocks_bullet(self) -> bool {
        matches!(self, Tile::Brick | Tile::CrackedBrick | Tile::Steel | Tile::Barrel | Tile::Heavy)
    }
    pub fn is_span(self) -> bool {
        matches!(self, Tile::Bridge | Tile::Tunnel)
    }
    pub fn blocks_sight(self) -> bool {
        matches!(self, Tile::Brick | Tile::CrackedBrick | Tile::Steel | Tile::Heavy)
    }
    pub fn is_portal(self) -> bool {
        matches!(self, Tile::PortalA | Tile::PortalB | Tile::PortalC)
    }
    /// Можно ли сюда доехать, хотя бы прострелив кирпич. Бочку объезжают.
    pub fn open(self) -> bool {
        !matches!(self, Tile::Steel | Tile::Water | Tile::Barrel)
    }
}

/// Класс танка: на какой дистанции он силён.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Class {
    /// Пулемёт: самый быстрый и скорострельный, но бьёт недалеко.
    Assault,
    /// Гаубица: снаряд взрывается и задевает всех врагов рядом.
    #[default]
    Medium,
    /// Рельсотрон: медленный, редкие, но мощные и быстрые снаряды.
    Sniper,
    /// Механик: бьёт током ближайшего врага перед собой и чинит своих,
    /// строит больше и быстрее.
    Mechanic,
}

/// Обзор, который есть у каждого танка; дальнобойным добавляется сверху.
const VIEW: i32 = 40;

/// Характеристики класса. Расчёты по ним ведёт только сервер; клиенту они
/// нужны, чтобы показать описание и полоску здоровья.
pub struct ClassStats {
    pub hp: u8,
    /// Сотые доли пикселя за такт.
    pub speed: i32,
    /// Тактов между выстрелами.
    pub cooldown: u32,
    /// Выстрелов подряд до перегрева или смены обоймы.
    pub burst: u8,
    /// Тактов без стрельбы, после которых пушка начинает восстанавливаться.
    pub rest: u32,
    /// Тактов на полное восстановление после этого.
    pub refill: u32,
    pub damage: u8,
    /// Урон врагам рядом с местом попадания.
    pub splash: u8,
    /// Дальность снаряда в пикселях.
    pub range: i32,
    /// Пикселей за такт.
    pub bullet_speed: i32,
    /// Сколько прочности возвращает союзнику один разряд.
    pub heal: u8,
    /// Какая доля урона врагам (в процентах) возвращается прочностью стрелку.
    pub drain: u16,
    /// Радиус обзора в пикселях: чуть больше дальности пушки, но не меньше `VIEW`.
    /// Всё, что за ним, сервер не присылает вовсе.
    pub view: i32,
}

impl Class {
    pub const ALL: [Class; 4] = [Class::Assault, Class::Medium, Class::Sniper, Class::Mechanic];

    /// Пушка остывает понемногу, а не меняет обойму целиком.
    pub fn cools(self) -> bool {
        matches!(self, Class::Assault | Class::Mechanic)
    }

    pub const fn stats(self) -> ClassStats {
        match self {
            Class::Assault => ClassStats {
                hp: 4 * UNIT,
                speed: 68,
                cooldown: 3,
                burst: 18,
                rest: 12,
                refill: 36,
                damage: 1,
                splash: 0,
                range: 29,
                bullet_speed: 3,
                heal: 0,
                drain: 25,
                view: VIEW,
            },
            Class::Medium => ClassStats {
                hp: 5 * UNIT,
                speed: 60,
                cooldown: 13,
                burst: 5,
                rest: 30,
                refill: 45,
                damage: UNIT,
                splash: 2,
                range: 46,
                bullet_speed: 2,
                heal: 0,
                drain: 0,
                view: VIEW + 12,
            },
            Class::Sniper => ClassStats {
                hp: 4 * UNIT,
                speed: 57,
                cooldown: 42,
                burst: 1,
                rest: 0,
                refill: 42,
                damage: 2 * UNIT,
                splash: 0,
                range: 90,
                bullet_speed: 9,
                heal: 0,
                drain: 0,
                view: VIEW + 56,
            },
            Class::Mechanic => ClassStats {
                hp: 4 * UNIT,
                speed: 63,
                cooldown: 5,
                burst: 12,
                rest: 12,
                refill: 48,
                damage: 1,
                splash: 0,
                range: 14,
                bullet_speed: 1,
                heal: 1,
                drain: 25,
                view: VIEW,
            },
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Class::Assault => "Пулемёт",
            Class::Medium => "Гаубица",
            Class::Sniper => "Рельсотрон",
            Class::Mechanic => "Механик",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Class::Assault => "ближний бой, длинные очереди до перегрева",
            Class::Medium => "средняя дистанция, взрыв задевает всех рядом",
            Class::Sniper => "дальний бой, редкий и почти мгновенный выстрел",
            Class::Mechanic => "поддержка: ток бьёт всех вблизи перед собой и чинит своих, усиливает блоки",
        }
    }

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickupKind {
    /// Полный ремонт.
    Repair,
    /// Поглощает одно попадание.
    Shield,
    /// Вдвое чаще выстрелы.
    Rapid,
    Speed,
    /// Двойной урон.
    Power,
    /// Снаряд ломает и кирпич, и сталь.
    Pierce,
    /// Невидимость для врагов, пока не стреляешь.
    Ghost,
    /// Видно всех врагов на карте, даже спрятавшихся.
    Radar,
    /// Ящик материалов: два блока для укреплений.
    Supplies,
}

impl PickupKind {
    pub const ALL: [PickupKind; 9] = [
        PickupKind::Repair,
        PickupKind::Shield,
        PickupKind::Rapid,
        PickupKind::Speed,
        PickupKind::Power,
        PickupKind::Pierce,
        PickupKind::Ghost,
        PickupKind::Radar,
        PickupKind::Supplies,
    ];

    pub fn title(self) -> &'static str {
        match self {
            PickupKind::Repair => "ремонт",
            PickupKind::Shield => "щит",
            PickupKind::Rapid => "скорострел",
            PickupKind::Speed => "ускорение",
            PickupKind::Power => "урон ×2",
            PickupKind::Pierce => "бронебой",
            PickupKind::Ghost => "невидимка",
            PickupKind::Radar => "радар",
            PickupKind::Supplies => "материалы",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reaction {
    Like,
    Laugh,
    Angry,
    Skull,
    Fire,
    Wave,
}

impl Reaction {
    pub const ALL: [Reaction; 6] =
        [Reaction::Like, Reaction::Laugh, Reaction::Angry, Reaction::Skull, Reaction::Fire, Reaction::Wave];

    pub fn emoji(self) -> &'static str {
        match self {
            Reaction::Like => "👍",
            Reaction::Laugh => "😂",
            Reaction::Angry => "😡",
            Reaction::Skull => "💀",
            Reaction::Fire => "🔥",
            Reaction::Wave => "👋",
        }
    }
}

/// Сложность ботов. Меняет только поведение: здоровье, урон, скорость и обзор
/// у всех одинаковы.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Skill {
    Easy,
    #[default]
    Normal,
    Hard,
    /// Решает обученная нейросеть, а не правила.
    Neuro,
}

impl Skill {
    pub const ALL: [Skill; 4] = [Skill::Easy, Skill::Normal, Skill::Hard, Skill::Neuro];

    pub fn title(self) -> &'static str {
        match self {
            Skill::Easy => "лёгкие",
            Skill::Normal => "средние",
            Skill::Hard => "сложные",
            Skill::Neuro => "нейросеть",
        }
    }
}

/// Для параметра командной строки `--skill`.
impl std::str::FromStr for Skill {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "easy" => Ok(Skill::Easy),
            "normal" => Ok(Skill::Normal),
            "hard" => Ok(Skill::Hard),
            "neuro" => Ok(Skill::Neuro),
            _ => Err("нужно easy, normal, hard или neuro".into()),
        }
    }
}

/// Бот, которого заказали в комнату.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BotSpec {
    /// В режимах без команд не важна.
    pub team: Team,
    pub skill: Skill,
    /// `None` — любой, по характеру бота.
    pub class: Option<Class>,
}

/// Какие боты будут в новой комнате.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Bots {
    /// Дополнять до `count` участников; людям боты уступают место.
    Fill { count: u8, skill: Skill },
    /// Ровно эти, сколько бы ни пришло людей. Не больше `MAX_FILL`.
    Exact(Vec<BotSpec>),
}

/// Сколько бафов появляется на карте.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Loot {
    None,
    Normal,
    Plenty,
}

impl Loot {
    pub const ALL: [Loot; 3] = [Loot::None, Loot::Normal, Loot::Plenty];

    pub fn title(self) -> &'static str {
        match self {
            Loot::None => "нет",
            Loot::Normal => "обычно",
            Loot::Plenty => "много",
        }
    }
}

/// Начатый поворот: куда и под каким углом танк сейчас, в долях `motion::ROUND`
/// по часовой стрелке от «вверх».
pub type Pivot = Option<(Dir, u8)>;

/// Чьими глазами смотрит игрок в командных режимах.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vision {
    /// Только своими.
    Own,
    /// Всей команды, а ещё видно вокруг своего флага на базе и на своих точках.
    Team,
}

/// Условия боя, которые выбирает создатель комнаты.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Rules {
    /// Мест для людей.
    pub seats: u8,
    /// Разминка перед каждым раундом, секунд.
    pub warmup: u8,
    /// Длительность раунда. В королевской битве не действует.
    pub minutes: u8,
    /// Сколько нужно для победы: подбитых, флагов или очков. `None` — как
    /// обычно в этом режиме. В королевской битве не действует.
    pub goal: Option<u16>,
    /// Через сколько секунд подбитый возвращается.
    pub respawn: u8,
    pub loot: Loot,
    /// Раунд начинает создатель комнаты, а не таймер.
    pub manual: bool,
    /// Можно ли ставить бой на паузу.
    pub pauses: bool,
    /// Пускать ли наблюдателей.
    pub watch: bool,
    /// Обзор; `None` — как задано в карте, а если и там не задано, то общий.
    pub vision: Option<Vision>,
    /// Танк поворачивается не мгновенно (`motion::steer`).
    pub slow_turn: bool,
}

impl Rules {
    pub fn usual(mode: Mode) -> Self {
        Self {
            seats: 16,
            warmup: 15,
            minutes: if matches!(mode, Mode::Ctf | Mode::Control) { 8 } else { 5 },
            goal: None,
            respawn: 3,
            loot: Loot::Normal,
            manual: false,
            pauses: true,
            watch: true,
            vision: None,
            slow_turn: true,
        }
    }

    /// Числа от клиента приводим к допустимым.
    pub fn tidy(self) -> Self {
        Self {
            seats: self.seats.clamp(1, MAX_SEATS),
            warmup: self.warmup.clamp(3, 120),
            minutes: self.minutes.clamp(1, 60),
            goal: self.goal.map(|g| g.clamp(1, 1000)),
            respawn: self.respawn.clamp(1, 30),
            ..self
        }
    }

    /// Короткий или лёгкий бой в рейтинг не идёт: победы было бы легко набрать.
    pub fn rated(&self, mode: Mode) -> bool {
        self.goal.is_none() && self.minutes >= Self::usual(mode).minutes
    }
}

/// Метка для своей команды.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum TeamCall {
    /// Туда, куда смотрит танк.
    Attack,
    /// К тому, кто зовёт.
    Help,
    /// Держать место, где стоит танк.
    Defend,
}

impl TeamCall {
    pub const ALL: [TeamCall; 3] = [TeamCall::Attack, TeamCall::Help, TeamCall::Defend];

    pub fn title(self) -> &'static str {
        match self {
            TeamCall::Attack => "Атакуем!",
            TeamCall::Help => "Помогите!",
            TeamCall::Defend => "Держим!",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChatScope {
    Lobby,
    Room,
    Team,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum ClientMsg {
    Hello {
        version: u16,
        name: String,
        /// Секрет, выданный сервером при первом входе под этим именем.
        token: Option<String>,
    },
    ListRooms,
    Leaderboard,
    CreateRoom {
        name: String,
        mode: Mode,
        bots: Bots,
        map: MapChoice,
        rules: Rules,
    },
    ListMaps,
    Preview(MapRef),
    JoinRoom(u32),
    /// Смотреть бой без танка: весь бой, без тумана, с задержкой.
    WatchRoom(u32),
    /// Выбор класса; вступает в силу при следующем появлении на поле.
    SetClass(Class),
    /// За какую команду играть; действует при входе в комнату. `Solo` — любая.
    SetTeam(Team),
    LeaveRoom,
    Input {
        /// Номер намерения: по нему клиент узнаёт, что сервер уже учёл.
        seq: u32,
        dir: Option<Dir>,
        fire: bool,
    },
    /// Поставить блок перед танком.
    Build,
    Chat {
        team_only: bool,
        text: String,
    },
    React(Reaction),
    Call(TeamCall),
    /// Кусок записи боя `id`, начиная с байта `from`.
    Demo {
        id: u32,
        from: u32,
    },
    Ping(u32),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct RoomInfo {
    pub id: u32,
    pub name: String,
    pub mode: Mode,
    pub humans: u8,
    pub bots: u8,
    /// `None` — состав разный.
    pub skill: Option<Skill>,
    pub max: u8,
    pub playing: bool,
    pub map: String,
    pub size: (u16, u16),
    pub map_version: u32,
    /// Идут ли бои в таблицу лидеров (на картах игроков — нет).
    pub rated: bool,
    pub rules: Rules,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct OnlinePlayer {
    pub name: String,
    /// Номер комнаты; `None` — в лобби.
    pub room: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct LeaderEntry {
    pub rank: u32,
    pub name: String,
    pub points: u32,
    pub kills: u32,
    pub deaths: u32,
    pub wins: u32,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct TankView {
    pub id: u32,
    pub x: i16,
    pub y: i16,
    pub dir: Dir,
    /// На верхнем уровне.
    pub up: bool,
    pub team: Team,
    pub class: Class,
    /// Поворачивается: куда и на каком он угле.
    pub pivot: Pivot,
    /// Под невидимостью (приходит только своим и тем, кто его раскрыл).
    pub ghost: bool,
    pub hp: u8,
    pub shield: bool,
    /// Тактов с последнего выстрела, не больше `IDLE`: по ним рисуют вспышку,
    /// отдачу и заряд рельсотрона.
    pub idle: u8,
    /// Мигает после появления и пока неуязвим.
    pub protected: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct BulletView {
    pub x: i16,
    pub y: i16,
    pub dir: Dir,
    pub team: Team,
    pub class: Class,
    /// Усиленный снаряд: двойной урон или бронебойный.
    pub heavy: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct PickupView {
    pub x: i16,
    pub y: i16,
    pub kind: PickupKind,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct FlagView {
    pub team: Team,
    pub x: i16,
    pub y: i16,
    pub home: bool,
    pub carrier: Option<u32>,
}

/// Контрольная точка. Кто и сколько врагов в круге — не сообщается, только то,
/// что точка спорная.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct PointView {
    /// Центр в половинах пикселя: середина карты бывает между пикселями.
    pub x2: i16,
    pub y2: i16,
    /// `Solo` — ничья.
    pub owner: Team,
    /// От −100 (полностью у красных) до 100 (у синих).
    pub progress: i8,
    pub contested: bool,
}

/// Радиус круга точки в пикселях (три с половиной клетки).
pub const POINT_RADIUS: i32 = 17;

pub const FFA_FRAGS: u16 = 15;
pub const TEAM_FRAGS: u16 = 30;
pub const CTF_CAPTURES: u16 = 3;

/// Сколько очков нужно для победы при таком числе точек.
pub fn control_goal(points: usize) -> u16 {
    100 * control_majority(points)
}

/// Большинство точек. За точки сверх него очков не дают.
pub fn control_majority(points: usize) -> u16 {
    points as u16 / 2 + 1
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum FxKind {
    Hit,
    Explosion,
    Pickup,
    /// Взрыв снаряда гаубицы.
    Blast,
    /// След рельсотрона за такт: куда летел и сколько пикселей. Место — его конец.
    Beam(Dir, u8),
    /// Разряд механика: сколько пикселей до цели и чинит ли он.
    Arc(i8, i8, bool),
}

pub const IDLE: u8 = 60;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Fx {
    pub kind: FxKind,
    pub x: i16,
    pub y: i16,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Winner {
    Draw,
    Player(String),
    Team(Team),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Phase {
    /// Разминка: ждём второго участника.
    Waiting,
    Countdown,
    Playing,
    Finished(Winner),
}

/// Безопасная зона королевской битвы, границы включительно.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Zone {
    pub x0: i16,
    pub y0: i16,
    pub x1: i16,
    pub y1: i16,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct You {
    pub team: Team,
    pub alive: bool,
    pub hp: u8,
    pub shield: bool,
    pub class: Class,
    /// Класс, который будет после следующего появления.
    pub next_class: Class,
    /// Действующие усиления и сколько секунд им осталось.
    pub effects: Vec<(PickupKind, u8)>,
    /// Секунд до возрождения; `None` — жив или ждёт следующего раунда.
    pub respawn_s: Option<u8>,
    /// Накопленная доля пикселя: нужна для точного предсказания движения.
    pub acc: i32,
    pub gun: GunView,
    /// Запас блоков и секунд до следующего (`None` — сам не растёт).
    pub blocks: u8,
    pub refill_s: Option<u8>,
    /// Клетка, где идёт стройка, и готовность в процентах.
    pub site: Option<((u16, u16), u8)>,
    pub cam_x: i16,
    pub cam_y: i16,
    /// Куда и как далеко смотрит камера.
    pub cam_dir: Dir,
    pub cam_up: bool,
    pub view: i16,
    /// Обзор общий с командой: туман рисуют по глазам всех своих.
    pub shared: bool,
    /// В этом бою поворот занимает время.
    pub slow_turn: bool,
}

/// Состояние своей пушки.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct GunView {
    /// Выстрелов до перегрева или конца обоймы.
    pub left: u8,
    /// Десятых долей секунды до конца перегрева или смены обоймы; 0 — стреляет.
    pub wait: u8,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Snapshot {
    pub tick: u32,
    pub phase: Phase,
    pub time_left: u16,
    /// Сколько секунд ещё стоит пауза; 0 — её нет.
    pub paused: u8,
    pub score: [u16; 2],
    pub alive: u8,
    pub you: You,
    pub tanks: Vec<TankView>,
    pub bullets: Vec<BulletView>,
    pub pickups: Vec<PickupView>,
    pub flags: Vec<FlagView>,
    pub points: Vec<PointView>,
    pub zone: Option<Zone>,
    pub fx: Vec<Fx>,
}

/// Итоги боя.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Report {
    pub mode: Mode,
    pub map: String,
    pub winner: Winner,
    pub score: [u16; 2],
    pub secs: u16,
    /// Лучшие вперёд.
    pub rows: Vec<ReportRow>,
}

impl Default for Report {
    fn default() -> Self {
        let (mode, winner) = (Mode::Ffa, Winner::Draw);
        Self { mode, map: String::new(), winner, score: [0; 2], secs: 0, rows: vec![] }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ReportRow {
    pub name: String,
    pub team: Team,
    pub bot: bool,
    pub kills: u16,
    pub deaths: u16,
    pub shots: u16,
    pub hits: u16,
    pub dealt: u16,
    pub taken: u16,
    pub picked: u16,
    pub built: u16,
    pub captures: u16,
    pub assists: u16,
    /// Секунда гибели в королевской битве; `None` — дожил.
    pub fell: Option<u16>,
}

impl ReportRow {
    /// Точность в процентах; без выстрелов её нет.
    pub fn accuracy(&self) -> Option<u32> {
        (self.shots > 0).then(|| (self.hits as u32 * 100 / self.shots as u32).min(100))
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct RosterEntry {
    pub id: u32,
    pub name: String,
    pub team: Team,
    pub class: Class,
    pub bot: bool,
    pub alive: bool,
    pub kills: u16,
    pub deaths: u16,
    pub captures: u16,
    /// Помощь в захвате точек.
    pub assists: u16,
    /// Связь потеряна, танк ждёт хозяина.
    pub away: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum FeedEvent {
    RoundStart,
    /// Связь с игроком потеряна; он ещё может вернуться.
    Lost(String),
    Back(String),
    Kill {
        killer: Option<String>,
        victim: String,
    },
    FlagTaken {
        by: String,
        flag: Team,
    },
    FlagDropped {
        flag: Team,
    },
    FlagReturned {
        flag: Team,
    },
    FlagCaptured {
        by: String,
        flag: Team,
    },
    /// Команда взяла точку; `by` сделал больше всех.
    PointTaken {
        by: String,
        point: u8,
        team: Team,
    },
    /// Точка перестала принадлежать команде.
    PointLost {
        point: u8,
        team: Team,
    },
    Joined(String),
    Left(String),
    /// Просит начать (`on`) или снять паузу: сколько голосов есть и сколько нужно.
    PauseVote {
        by: String,
        on: bool,
        have: u8,
        need: u8,
    },
    Paused(String),
    Resumed(String),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum ServerMsg {
    Welcome {
        id: u32,
        name: String,
        server: String,
        /// Присутствует только при первой регистрации имени.
        token: Option<String>,
    },
    /// Отказ, соединение остаётся.
    Notice(String),
    /// Соединение будет закрыто.
    Fatal(String),
    Rooms(Vec<RoomInfo>),
    Maps(Vec<MapInfo>),
    Preview {
        of: MapRef,
        map: MapData,
    },
    Leaderboard {
        top: Vec<LeaderEntry>,
        you: Option<LeaderEntry>,
    },
    Joined {
        room: u32,
        name: String,
        mode: Mode,
    },
    LeftRoom,
    /// Условия боя и кто может его начинать; в общих боях — никто.
    Lobby {
        host: Option<String>,
        rules: Rules,
    },
    Map(MapData),
    /// Изменения карты: индекс клетки и новое значение.
    Tiles(Vec<(u16, Tile)>),
    Snapshot {
        /// Последнее учтённое намерение и сколько тактов оно уже действует.
        ack: (u32, u32),
        snap: Snapshot,
    },
    Roster(Vec<RosterEntry>),
    Feed(FeedEvent),
    Chat {
        scope: ChatScope,
        from: String,
        team: Team,
        text: String,
    },
    React {
        id: u32,
        name: String,
        reaction: Reaction,
    },
    /// Метка товарища; противнику не отправляется.
    Call {
        id: u32,
        call: TeamCall,
        x: i16,
        y: i16,
    },
    /// Итоги боя; `demo` — номер и размер записи, если её можно скачать.
    Report {
        report: Report,
        demo: Option<(u32, u32)>,
    },
    DemoPart {
        id: u32,
        from: u32,
        data: Vec<u8>,
    },
    Pong(u32),
    /// Кто подключён: приходит вслед за `Rooms`. В списке не больше
    /// `MAX_ONLINE` имён, первым — сам получатель; `total` — сколько всего.
    Online {
        players: Vec<OnlinePlayer>,
        total: u32,
    },
}

/// Сколько байт записи помещается в одно сообщение.
pub const DEMO_PART: usize = 32 * 1024;

// ---------------------------------------------------------------- кадры

/// Кадр: длина (u16 LE) и тело в формате postcard.
pub fn encode<T: Serialize>(msg: &T) -> io::Result<Vec<u8>> {
    let body = postcard::to_stdvec(msg).map_err(bad_data)?;
    if body.len() + crypto::OVERHEAD > u16::MAX as usize {
        return Err(bad_data("слишком большой кадр"));
    }
    let len = body.len() as u16;
    let mut out = Vec::with_capacity(body.len() + 2);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Разбор тела кадра. Лишние байты в хвосте считаются ошибкой.
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    let (msg, rest) = postcard::take_from_bytes(body).map_err(bad_data)?;
    if !rest.is_empty() {
        return Err(bad_data("лишние данные в кадре"));
    }
    Ok(msg)
}

fn bad_data<E: Into<Box<dyn std::error::Error + Send + Sync>>>(e: E) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

// ---------------------------------------------------------------- текст

/// Убирает управляющие символы (в том числе ESC — иначе через чат можно было
/// бы управлять чужим терминалом) и невидимые знаки, обрезает по длине.
pub fn clean_text(s: &str, max: usize) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| {
            !c.is_control()
                && !matches!(c as u32,
                    0x00AD | 0x0300..=0x036F | 0x061C | 0x115F..=0x1160 | 0x17B4..=0x17B5
                    | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F
                    | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFF
                    | 0xE0000..=0xE0FFF)
        })
        .take(max)
        .collect();
    s.trim().to_string()
}

/// Имя: латиница, кириллица (включая казахскую), цифры, `_` и `-`.
pub fn valid_name(s: &str) -> bool {
    let n = s.chars().count();
    (MIN_NAME..=MAX_NAME).contains(&n)
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || c == '_'
                || c == '-'
                || (('\u{0400}'..='\u{052F}').contains(&c) && c.is_alphabetic())
        })
}

// ---------------------------------------------------------------- поиск в LAN

const PROBE_MAGIC: &[u8; 8] = b"TANKI?01";
/// Запрос длиннее ответа, чтобы сервер нельзя было использовать для усиления
/// UDP-атак с подменой адреса.
pub const PROBE_LEN: usize = 128;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ServerAd {
    pub magic: [u8; 8],
    pub version: u16,
    pub name: String,
    pub port: u16,
    pub players: u16,
}

/// Порты поиска. Они не зависят от игрового: тот приходит в ответе. Обычно
/// хватает первого, остальные — для нескольких серверов на одном компьютере.
pub const SEARCH_PORTS: std::ops::Range<u16> = DEFAULT_PORT..DEFAULT_PORT + 4;

/// Адрес этого компьютера в локальной сети. Ничего не отправляет: система лишь
/// выбирает, через какую карту пошёл бы пакет.
pub fn local_ip() -> Option<std::net::Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("10.255.255.255:1").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

pub fn probe_packet() -> [u8; PROBE_LEN] {
    let mut p = [0u8; PROBE_LEN];
    p[..8].copy_from_slice(PROBE_MAGIC);
    p
}

pub fn is_probe(p: &[u8]) -> bool {
    p.len() == PROBE_LEN && p.starts_with(PROBE_MAGIC)
}

impl ServerAd {
    pub const MAGIC: [u8; 8] = *b"TANKI!01";

    pub fn new(name: &str, port: u16, players: u16) -> Self {
        Self { magic: Self::MAGIC, version: VERSION, name: clean_text(name, 24), port, players }
    }
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        postcard::to_stdvec(self).map_err(bad_data)
    }
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let mut ad: ServerAd = decode(b).ok()?;
        ad.name = clean_text(&ad.name, 24);
        (ad.magic == Self::MAGIC).then_some(ad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let m = ClientMsg::Input { seq: 7, dir: Some(Dir::Left), fire: true };
        let bytes = encode(&m).unwrap();
        assert_eq!(decode::<ClientMsg>(&bytes[2..]).unwrap(), m);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(decode::<ClientMsg>(&[250, 1, 2]).is_err());
        let mut b = encode(&ClientMsg::ListRooms).unwrap()[2..].to_vec();
        b.push(0);
        assert!(decode::<ClientMsg>(&b).is_err());
    }

    #[test]
    fn text_is_cleaned() {
        assert_eq!(clean_text("\x1b[2Jпривет\u{202E}\n", 50), "[2Jпривет");
        assert_eq!(clean_text("абвгд", 3), "абв");
    }

    #[test]
    fn names() {
        assert!(valid_name("Нұрғиса"));
        assert!(valid_name("ab_1"));
        assert!(!valid_name("a"));
        assert!(!valid_name("a b"));
        assert!(!valid_name("слишком_длинное_имя"));
    }

    #[test]
    fn ad_fits_probe() {
        let ad = ServerAd::new(&"щ".repeat(100), 7878, 65535);
        let b = ad.to_bytes().unwrap();
        assert!(b.len() < PROBE_LEN);
        assert_eq!(ServerAd::from_bytes(&b), Some(ad));
    }
}
