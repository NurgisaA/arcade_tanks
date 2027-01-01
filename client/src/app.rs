//! Состояние клиента. Здесь нет игровой логики: только то, что прислал сервер.

use crate::controls::{digit, latin, Controls};
use crate::crew::{self, Editor};
use crate::demo::{Download, Player};
use crate::fog::Fog;
use crate::gfx::Gfx;
use crate::net::{split_code, Conn, Expect, Finder, NetEvent, OpenError};
use crate::profile::Profile;
use crate::smooth::{Pos, Smooth};
use crate::tips::Tips;
use crate::trail::Trail;
use crate::world::Floor;
use protocol::sight::Eye;
use protocol::*;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CHAT_KEEP: usize = 100;
const MAX_ADDRESS: usize = 100;

pub struct ChatLine {
    pub scope: ChatScope,
    pub from: String,
    pub team: Team,
    pub text: String,
}

#[derive(Default)]
pub struct Chat {
    pub lines: VecDeque<ChatLine>,
    /// `Some(только команде)`, пока открыта строка ввода.
    pub open: Option<bool>,
    pub input: String,
}

pub struct Match {
    pub name: String,
    pub mode: Mode,
    pub map: Option<MapData>,
    /// Кадр для показа: снимки сервера после сглаживания.
    pub snap: Option<Snapshot>,
    pub tanks: HashMap<u32, Pos>,
    pub cam: Pos,
    /// Куда и как далеко смотрит танк, в пикселях мира; поворачивается плавно.
    pub look: Pos,
    /// По каждой оси: где камера и с какого времени там стоит.
    camera_since: [(f32, Instant); 2],
    pub roster: Vec<RosterEntry>,
    pub feed: VecDeque<FeedEvent>,
    pub fx: Vec<(Instant, Fx)>,
    pub reactions: HashMap<u32, (Instant, Reaction)>,
    /// Метки товарищей: по одной на каждого.
    pub calls: HashMap<u32, (Instant, TeamCall, Pos)>,
    pub bases: [Option<(i16, i16)>; 2],
    sent: (Option<Dir>, bool),
    seq: u32,
    smooth: Smooth,
    pub fog: Fog,
    pub trail: Trail,
    /// Заполняется при отрисовке.
    pub ground: Mutex<Floor>,
    lit_at: Instant,
    born: Instant,
    /// Время записи; в игре время обычное.
    clock: Option<f64>,
}

pub struct NewRoom {
    pub field: usize,
    pub name: String,
    pub mode: usize,
    pub fill: u8,
    /// Боты по списку из профиля, а не «сколько не хватает».
    pub own: bool,
    pub editor: Option<Editor>,
    /// Номер в списке `App::map_choices`.
    pub map: usize,
    /// Карты с этого компьютера.
    local: Vec<MapData>,
}

pub struct MapOption {
    pub title: String,
    pub choice: MapChoice,
}

#[derive(Default)]
pub struct Lobby {
    pub rooms: Vec<RoomInfo>,
    pub selected: usize,
    pub top: Vec<LeaderEntry>,
    pub you: Option<LeaderEntry>,
    /// Кто подключён (список может быть неполным) и сколько всего.
    pub online: Vec<OnlinePlayer>,
    pub online_total: usize,
    pub create: Option<NewRoom>,
    pub maps: Vec<MapInfo>,
    /// Полученные превью и время запросов.
    previews: HashMap<MapRef, MapData>,
    asked: HashMap<MapRef, Instant>,
}

/// За столько секунд камера проходит две трети пути к новому взгляду.
const LOOK: f32 = 0.18;

/// Сколько пытаемся вернуться: столько же сервер держит место.
const REJOIN: Duration = Duration::from_secs(60);

/// Возвращение после обрыва связи.
struct Rejoin {
    address: String,
    room: Option<u32>,
    since: Instant,
    /// Когда пробовать снова.
    next: Instant,
    attempt: Option<Receiver<Result<Conn, OpenError>>>,
}

/// Запись последнего боя: можно ли её скачать и что уже скачано.
pub enum Save {
    None,
    /// Номер и размер записи на сервере.
    Offer(u32, u32),
    Loading(Download),
    Done,
}

pub enum Screen {
    Connect,
    Lobby,
    Game(Box<Match>),
}

pub struct App {
    pub screen: Screen,
    pub quit: bool,
    /// Терминал показывает любые цвета, а не только 256.
    pub truecolor: bool,
    /// Отрисовка крупного масштаба.
    pub gfx: Gfx,
    pub profile: Profile,
    pub finder: Finder,
    /// Открытая запись боя: тогда сети нет.
    pub demo: Option<Player>,
    /// Итоги последнего боя.
    pub report: Option<Report>,
    /// Открыты ли они посреди следующего боя.
    pub show_report: bool,
    /// Открытый список и когда его открыли.
    menu: Option<(Menu, Instant)>,
    pub save: Save,
    /// Экран входа: 0 — имя, 1 — адрес, дальше найденные серверы.
    pub field: usize,
    /// Куда подключаемся; может быть с кодом: «адрес#код».
    pub connecting: Option<String>,
    /// Сервер с незнакомым ключом по знакомому адресу: ждём решения игрока.
    pub untrusted: Option<(String, String)>,
    pub conn: Option<Conn>,
    rejoin: Option<Rejoin>,
    /// Комната, в которой мы сейчас или куда возвращаемся.
    room: Option<u32>,
    /// Просьба вернуться отправлена, ждём ответа.
    returning: bool,
    pub me: u32,
    pub name: String,
    pub server: String,
    pub lobby: Lobby,
    pub chat: Chat,
    pub controls: Controls,
    pub tips: Tips,
    /// Открытая страница помощи.
    pub help: Option<usize>,
    /// Для мерцания рисунков вне боя.
    pub started: Instant,
    pub notice: Option<(Instant, String)>,
    /// Номер новой версии, если она вышла.
    pub update: Option<String>,
    pub updates: Option<Receiver<String>>,
    pub ping: Option<u128>,
    ping_sent: Option<(u32, Instant)>,
    next_ping: Instant,
    next_refresh: Instant,
}

/// Список в бою: буква открывает его, цифра выбирает.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Menu {
    Calls,
    Reactions,
}

impl Menu {
    /// Столько ждём цифру.
    const WAIT: Duration = Duration::from_secs(4);

    pub fn items(self) -> Vec<&'static str> {
        match self {
            Menu::Calls => TeamCall::ALL.iter().map(|c| c.title()).collect(),
            Menu::Reactions => Reaction::ALL.iter().map(|r| r.emoji()).collect(),
        }
    }
}

impl App {
    pub fn new(profile: Profile, releases: bool) -> Self {
        let field = if profile.name.is_empty() { 0 } else { 1 };
        Self {
            screen: Screen::Connect,
            quit: false,
            truecolor: true,
            gfx: Gfx::default(),
            profile,
            finder: Finder::new(),
            demo: None,
            report: None,
            show_report: false,
            menu: None,
            save: Save::None,
            field,
            connecting: None,
            untrusted: None,
            conn: None,
            rejoin: None,
            room: None,
            returning: false,
            me: 0,
            name: String::new(),
            server: String::new(),
            lobby: Lobby::default(),
            chat: Chat::default(),
            controls: Controls::new(releases),
            tips: Tips::default(),
            help: None,
            started: Instant::now(),
            notice: None,
            update: None,
            updates: None,
            ping: None,
            ping_sent: None,
            next_ping: Instant::now(),
            next_refresh: Instant::now(),
        }
    }

    /// Сколько секунд осталось на возвращение, если связь потеряна.
    pub fn rejoin_left(&self) -> Option<u64> {
        self.rejoin.as_ref().map(|r| REJOIN.saturating_sub(r.since.elapsed()).as_secs())
    }

    /// Сервер проверен: представляемся. Токен уходит только владельцу ключа.
    fn greet(&mut self, address: String, mut conn: Conn) {
        let name = self.profile.name.trim().to_string();
        let token = self.profile.token(&address, &conn.server_key, &name);
        conn.send(&ClientMsg::Hello { version: VERSION, token, name });
        self.server = address;
        self.conn = Some(conn);
    }

    fn expect(&self, address: &str, code: Option<String>) -> Expect {
        Expect { key: self.profile.server_key(address).map(String::from), code }
    }

    /// Связь пропала. Экран не трогаем: пробуем вернуться туда же.
    fn on_lost(&mut self) {
        self.conn = None;
        self.controls.stop();
        self.chat.open = None;
        (self.ping, self.ping_sent) = (None, None);
        let now = Instant::now();
        match &mut self.rejoin {
            Some(r) => r.next = now + Duration::from_secs(1),
            // Сервер ни разу не ответил: возвращаться некуда.
            None if self.me == 0 => {
                self.disconnect();
                self.say("Сервер закрыл соединение");
            }
            None => {
                if self.room.is_none() {
                    self.say("Связь потеряна, подключаемся снова…");
                }
                let address = self.profile.address.clone();
                self.rejoin = Some(Rejoin { address, room: self.room, since: now, next: now, attempt: None });
            }
        }
    }

    fn try_rejoin(&mut self, now: Instant) {
        let Some(r) = &mut self.rejoin else { return };
        if r.since.elapsed() > REJOIN {
            self.disconnect();
            return self.say("Вернуться не удалось: сервер не отвечает");
        }
        match r.attempt.as_ref().map(|a| a.try_recv()) {
            Some(Ok(Ok(conn))) => {
                r.attempt = None;
                let address = r.address.clone();
                self.greet(address, conn);
            }
            Some(Ok(Err(OpenError::NewKey(key)))) => {
                let address = r.address.clone();
                self.disconnect();
                self.untrusted = Some((address, key));
            }
            Some(Err(TryRecvError::Empty)) => {}
            Some(_) => {
                r.attempt = None;
                r.next = now + Duration::from_secs(1);
            }
            None if now >= r.next => {
                let address = r.address.clone();
                let expect = self.expect(&address, None);
                self.rejoin.as_mut().unwrap().attempt = Some(Conn::open_later(address, expect));
            }
            None => {}
        }
    }

    /// Выход из игры: без этого сервер ещё минуту ждал бы возвращения.
    pub fn goodbye(&mut self) {
        if self.room.is_some() {
            self.send(ClientMsg::LeaveRoom);
        }
    }

    fn send(&mut self, m: ClientMsg) {
        if let Some(c) = &mut self.conn {
            c.send(&m);
        }
    }

    /// Открывает запись вместо игры.
    pub fn watch(&mut self, player: Player) {
        self.me = player.me();
        self.name = player.name();
        self.on_msg(player.joined());
        self.report = Some(player.report().clone());
        self.demo = Some(player);
        if let Screen::Game(m) = &mut self.screen {
            m.smooth = Smooth::new(0, 0.0);
        }
    }

    fn play_demo(&mut self, now: Instant) {
        let Some(mut p) = self.demo.take() else { return };
        p.advance(now);
        while let Some(m) = p.poll() {
            if let Screen::Game(g) = &mut self.screen {
                g.clock = Some(p.time());
            }
            self.on_msg(m);
        }
        if let Screen::Game(m) = &mut self.screen {
            m.clock = Some(p.time());
            m.fx.retain(|(t, _)| t.elapsed() < Duration::from_millis(500));
            m.compose();
        }
        self.demo = Some(p);
    }

    fn demo_switch(&mut self, by: isize) {
        let Some(p) = &mut self.demo else { return };
        let frame = p.switch(by);
        (self.me, self.name) = (p.me(), p.name());
        if let Screen::Game(m) = &mut self.screen {
            m.smooth = Smooth::new(0, p.time());
            m.fx.clear();
            m.trail = Trail::default();
        }
        if let Some(frame) = frame {
            self.on_msg(frame);
        }
    }

    fn demo_key(&mut self, code: KeyCode) {
        let Some(p) = &mut self.demo else { return };
        match code {
            KeyCode::Esc => self.quit = true,
            KeyCode::Char(' ') => p.paused = !p.paused,
            KeyCode::Char(c) if latin(c) == 'i' => self.show_report = !self.show_report,
            KeyCode::Tab | KeyCode::Right | KeyCode::Down => self.demo_switch(1),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Up => self.demo_switch(-1),
            KeyCode::Char(c @ ('1' | '2' | '4')) => p.speed = c as u8 - b'0',
            KeyCode::Char(c) if latin(c) == 'r' => {
                if let Some(mut p) = self.demo.take() {
                    p.rewind();
                    self.show_report = false;
                    self.watch(p);
                }
            }
            KeyCode::Char(c) if latin(c) == 'z' => self.profile.zoom = self.profile.zoom.next(),
            KeyCode::Char(c) if latin(c) == 'm' => self.profile.minimap = !self.profile.minimap,
            _ => {}
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((Instant::now(), text.into()));
    }

    // ------------------------------------------------------------ сеть

    /// Выполняется уже после отрисовки надписи «Подключение…».
    pub fn connect_now(&mut self) {
        let Some(address) = self.connecting.take() else { return };
        let (address, code) = split_code(&address);
        match Conn::open(&address, &self.expect(&address, code)) {
            Ok(c) => {
                self.notice = None;
                self.greet(address, c);
            }
            Err(OpenError::NewKey(key)) => self.untrusted = Some((address, key)),
            Err(OpenError::Io(e)) => self.say(format!("Не удалось подключиться к {address}: {e}")),
        }
    }

    pub fn disconnect(&mut self) {
        self.goodbye();
        self.conn = None;
        (self.rejoin, self.room, self.returning) = (None, None, false);
        self.me = 0;
        self.screen = Screen::Connect;
        self.lobby = Lobby::default();
        self.chat = Chat::default();
        self.controls.stop();
        self.ping = None;
        self.ping_sent = None;
    }

    /// Регулярная работа: приём сообщений, пинг, отправка ввода.
    pub fn update(&mut self) {
        let now = Instant::now();
        if let Some(v) = self.updates.as_ref().and_then(|u| u.try_recv().ok()) {
            self.update = Some(v);
        }
        if self.notice.as_ref().is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(6)) {
            self.notice = None;
        }
        if self.demo.is_some() {
            return self.play_demo(now);
        }
        if self.conn.is_none() {
            self.finder.poll();
            self.try_rejoin(now);
            return;
        }
        while let Some(e) = self.conn.as_ref().and_then(|c| c.rx.try_recv().ok()) {
            match e {
                NetEvent::Msg(m) => self.on_msg(*m),
                NetEvent::Closed => self.on_lost(),
            }
        }
        if self.me == 0 || self.rejoin.is_some() || self.conn.is_none() {
            return; // ждём Welcome
        }
        if now >= self.next_ping {
            self.next_ping = now + Duration::from_secs(2);
            let n = self.ping_sent.map_or(0, |(n, _)| n.wrapping_add(1));
            self.ping_sent = Some((n, now));
            self.send(ClientMsg::Ping(n));
        }
        if matches!(self.screen, Screen::Lobby) && now >= self.next_refresh {
            self.next_refresh = now + Duration::from_secs(2);
            self.send(ClientMsg::ListRooms);
            self.send(ClientMsg::Leaderboard);
        }
        if matches!(self.screen, Screen::Lobby) {
            self.ask_preview(now);
        }
        let ask = match &mut self.save {
            Save::Loading(d) => d.ask(now).map(|from| ClientMsg::Demo { id: d.id, from }),
            _ => None,
        };
        if let Some(m) = ask {
            self.send(m);
        }
        let state = self.controls.state();
        if let Screen::Game(m) = &mut self.screen {
            m.fx.retain(|(t, _)| t.elapsed() < Duration::from_millis(500));
            m.calls.retain(|_, (t, ..)| t.elapsed() < Duration::from_secs(6));
            m.reactions.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(3));
            if m.sent != state {
                m.sent = state;
                m.seq = m.seq.wrapping_add(1);
                let seq = m.seq;
                if let Some(map) = &m.map {
                    m.smooth.input(m.now(), map, seq, state.0);
                }
                self.send(ClientMsg::Input { seq, dir: state.0, fire: state.1 });
            }
        }
        if let Screen::Game(m) = &mut self.screen {
            m.compose();
            self.tips.update(now, m, self.me, &mut self.profile);
        }
    }

    fn on_msg(&mut self, msg: ServerMsg) {
        // Текст чистим и здесь: чужому серверу тоже нельзя доверять.
        match msg {
            ServerMsg::Welcome { id, name, server, token } => {
                self.me = id;
                self.name = clean_text(&name, MAX_NAME);
                let address = std::mem::replace(&mut self.server, clean_text(&server, 24));
                self.profile.address = address.clone();
                if let Some(key) = self.conn.as_ref().map(|c| c.server_key.clone()) {
                    // На этом же компьютере подменять сервер некому.
                    let own = address.starts_with("127.") || address.starts_with("localhost");
                    if self.profile.server_key(&address).is_none() && !own {
                        self.say(format!("Новый сервер. Сверьте код с хозяином: {}", code_of(&key)));
                    }
                    self.profile.logged_in(&address, &key, &name, token);
                }
                if let Err(e) = self.profile.save() {
                    self.say(format!("Профиль не сохранён: {e}"));
                }
                self.next_refresh = Instant::now();
                self.send(ClientMsg::SetClass(self.profile.class));
                self.send(ClientMsg::SetTeam(self.profile.team));
                self.room = self.rejoin.take().and_then(|r| r.room);
                if let Some(room) = self.room {
                    // Прежний экран остаётся, пока сервер не ответит.
                    self.returning = true;
                    self.send(ClientMsg::JoinRoom(room));
                } else {
                    self.screen = Screen::Lobby;
                }
            }
            ServerMsg::Notice(t) => {
                if std::mem::take(&mut self.returning) {
                    // Место не дождалось: например, комнаты уже нет.
                    self.room = None;
                    self.screen = Screen::Lobby;
                }
                self.say(clean_text(&t, 200));
            }
            ServerMsg::Fatal(t) => {
                self.disconnect();
                self.say(clean_text(&t, 200));
            }
            ServerMsg::Rooms(mut r) => {
                for r in &mut r {
                    r.name = clean_text(&r.name, MAX_ROOM_NAME);
                    r.map = clean_text(&r.map, MAX_MAP_NAME);
                }
                self.lobby.selected = self.lobby.selected.min(r.len().saturating_sub(1));
                self.lobby.rooms = r;
            }
            ServerMsg::Online { mut players, total } => {
                players.iter_mut().for_each(|p| p.name = clean_text(&p.name, MAX_NAME));
                self.lobby.online_total = players.len().max(total as usize);
                self.lobby.online = players;
            }
            ServerMsg::Preview { of, mut map } => {
                if !map.tiles.is_empty() && map.tiles.len() == map.w as usize * map.h as usize {
                    map.name = clean_text(&map.name, MAX_MAP_NAME);
                    if let MapRef::Room { room, .. } = of {
                        // Прошлые карты этой комнаты больше не понадобятся.
                        self.lobby
                            .previews
                            .retain(|k, _| !matches!(k, MapRef::Room { room: r, .. } if *r == room));
                    }
                    self.lobby.previews.insert(of, map);
                }
            }
            ServerMsg::Maps(maps) => {
                // Название — ключ для сервера, поэтому неподходящие пропускаем.
                let ok = |m: &MapInfo| clean_text(&m.name, MAX_MAP_NAME) == m.name;
                self.lobby.maps = maps.into_iter().filter(ok).collect();
            }
            ServerMsg::Leaderboard { mut top, you } => {
                top.iter_mut().for_each(|e| e.name = clean_text(&e.name, MAX_NAME));
                self.lobby.top = top;
                self.lobby.you = you;
            }
            ServerMsg::Joined { room, name, mode } => {
                self.room = Some(room);
                self.controls.stop();
                if !std::mem::take(&mut self.returning) {
                    self.chat = Chat::default();
                }
                self.lobby.create = None;
                self.screen = Screen::Game(Box::new(Match {
                    name: clean_text(&name, MAX_ROOM_NAME),
                    mode,
                    map: None,
                    snap: None,
                    tanks: HashMap::new(),
                    cam: (0.0, 0.0),
                    look: (0.0, 0.0),
                    camera_since: [(0.0, Instant::now()); 2],
                    fog: Fog::default(),
                    trail: Trail::default(),
                    ground: Default::default(),
                    lit_at: Instant::now(),
                    roster: vec![],
                    feed: VecDeque::new(),
                    fx: vec![],
                    reactions: HashMap::new(),
                    calls: HashMap::new(),
                    bases: [None; 2],
                    sent: (None, false),
                    seq: 0,
                    smooth: Smooth::new(self.me, 0.0),
                    born: Instant::now(),
                    clock: None,
                }));
            }
            ServerMsg::LeftRoom => {
                self.room = None;
                (self.report, self.show_report, self.save) = (None, false, Save::None);
                self.screen = Screen::Lobby;
                self.chat = Chat::default();
                self.next_refresh = Instant::now();
            }
            ServerMsg::Report { mut report, demo } => {
                report.rows.truncate(64);
                self.report = Some(report);
                self.save = demo.map_or(Save::None, |(id, size)| Save::Offer(id, size));
            }
            ServerMsg::DemoPart { id, from, data } => {
                let Save::Loading(d) = &mut self.save else { return };
                if d.part(id, from, &data, Instant::now()) {
                    let map = self.report.as_ref().map_or("", |r| &r.map);
                    self.save = match d.save(map) {
                        Ok(path) => {
                            self.say(format!("Запись: {}", path.display()));
                            Save::Done
                        }
                        Err(e) => {
                            let text = format!("Запись не сохранена: {e}");
                            self.say(text);
                            Save::None
                        }
                    };
                }
            }
            ServerMsg::Pong(n) => {
                if let Some((_, t)) = self.ping_sent.filter(|(m, _)| *m == n) {
                    self.ping = Some(t.elapsed().as_millis());
                }
            }
            ServerMsg::Chat { scope, from, team, text } => {
                self.chat.lines.push_back(ChatLine {
                    scope,
                    from: clean_text(&from, MAX_NAME),
                    team,
                    text: clean_text(&text, MAX_CHAT),
                });
                if self.chat.lines.len() > CHAT_KEEP {
                    self.chat.lines.pop_front();
                }
            }
            other => {
                if let Screen::Game(m) = &mut self.screen {
                    match (&other, &m.map) {
                        (ServerMsg::Map(_), _) => self.gfx.stale(),
                        (ServerMsg::Tiles(list), Some(map)) => list
                            .iter()
                            .map(|(i, _)| (*i as i32 % map.w as i32, *i as i32 / map.w as i32))
                            .for_each(|at| self.gfx.changed(at)),
                        _ => {}
                    }
                    m.on_msg(other);
                }
            }
        }
    }

    // ------------------------------------------------------------ ввод

    pub fn on_event(&mut self, e: Event) {
        match e {
            Event::Key(k) => self.on_key(k),
            // Без фокуса отпускание клавиши не придёт — останавливаемся сразу.
            Event::FocusLost => self.controls.stop(),
            _ => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, KeyCode::Char(c) if latin(c) == 'c') {
            self.quit = true;
            return;
        }
        if let Some(page) = self.help {
            if k.kind != KeyEventKind::Release {
                self.help_key(page, k.code);
            }
            return;
        }
        if self.demo.is_some() {
            if k.kind == KeyEventKind::Press {
                self.demo_key(k.code);
            }
            return;
        }
        if self.rejoin.is_some() {
            if k.code == KeyCode::Esc && k.kind == KeyEventKind::Press {
                self.disconnect();
            }
            return;
        }
        let typing = self.chat.open.is_some();
        if !typing && !ctrl && matches!(self.screen, Screen::Game(_)) {
            self.tips.key(k.code, &mut self.profile);
        }
        // В имени комнаты «?» — обычный знак.
        let naming = matches!(self.screen, Screen::Lobby) && self.lobby.create.is_some();
        let asks = k.code == KeyCode::F(1) || k.code == KeyCode::Char('?') && !naming;
        if asks && !typing && self.untrusted.is_none() && k.kind == KeyEventKind::Press {
            self.controls.stop();
            self.help = Some(0);
            return;
        }
        if matches!(self.screen, Screen::Game(_)) && !typing && !ctrl && self.controls.key(k) {
            return;
        }
        if k.kind == KeyEventKind::Release || ctrl {
            return;
        }
        // Удержание не должно ставить блок за блоком и мигать списком.
        let build = matches!(k.code, KeyCode::Char(c) if "fgr".contains(latin(c)));
        if build && !typing && k.kind == KeyEventKind::Repeat && matches!(self.screen, Screen::Game(_)) {
            return;
        }
        if typing {
            return self.chat_key(k.code);
        }
        match self.screen {
            Screen::Connect => self.connect_key(k.code),
            Screen::Lobby if self.lobby.create.is_some() => self.create_key(k.code),
            Screen::Lobby => self.lobby_key(k.code),
            Screen::Game(_) => self.game_key(k.code),
        }
    }

    fn help_key(&mut self, page: usize, code: KeyCode) {
        use crate::help::PAGES;
        self.help = match code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::F(1) | KeyCode::Char('?') => None,
            KeyCode::Right | KeyCode::Tab => Some((page + 1) % PAGES),
            KeyCode::Left | KeyCode::BackTab => Some((page + PAGES - 1) % PAGES),
            KeyCode::Char(c) if latin(c) == 't' => {
                self.profile.tips_off = !self.profile.tips_off;
                if !self.profile.tips_off {
                    self.profile.tips_seen.clear(); // показать все заново
                }
                Some(page)
            }
            _ => Some(page),
        };
    }

    /// Следующий класс танка; в бою подействует после возрождения.
    fn cycle_class(&mut self) {
        self.profile.class = self.profile.class.next();
        self.send(ClientMsg::SetClass(self.profile.class));
    }

    /// Команда для следующего входа в комнату: любая, красные или синие.
    fn cycle_team(&mut self, code: KeyCode) {
        self.profile.team = match (self.profile.team, code == KeyCode::Right) {
            (Team::Solo, true) | (Team::Blue, false) => Team::Red,
            (Team::Red, true) | (Team::Solo, false) => Team::Blue,
            _ => Team::Solo,
        };
        self.send(ClientMsg::SetTeam(self.profile.team));
    }

    fn open_chat(&mut self, team_only: bool) {
        self.controls.stop();
        self.chat.open = Some(team_only);
        self.chat.input.clear();
    }

    fn chat_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => self.chat.open = None,
            KeyCode::Enter => {
                let team_only = self.chat.open.take().unwrap_or(false);
                let text = std::mem::take(&mut self.chat.input);
                if !text.trim().is_empty() {
                    self.send(ClientMsg::Chat { team_only, text });
                }
            }
            _ => edit(&mut self.chat.input, code, MAX_CHAT),
        }
    }

    fn connect_key(&mut self, code: KeyCode) {
        if let Some((address, key)) = self.untrusted.take() {
            match code {
                KeyCode::Char(c) if latin(c) == 'y' => {
                    self.profile.trust(&address, &key);
                    self.me = 0;
                    self.connecting = Some(address);
                }
                KeyCode::Esc => {}
                _ => self.untrusted = Some((address, key)),
            }
            return;
        }
        let servers: Vec<(String, u16)> =
            self.finder.list().iter().map(|(a, ad)| (a.to_string(), ad.version)).collect();
        let count = 2 + servers.len();
        self.field = self.field.min(count - 1);
        match code {
            KeyCode::Esc => self.quit = true,
            KeyCode::Up | KeyCode::BackTab => self.field = (self.field + count - 1) % count,
            KeyCode::Down | KeyCode::Tab => self.field = (self.field + 1) % count,
            KeyCode::Enter => {
                if !valid_name(self.profile.name.trim()) {
                    self.field = 0;
                    return self.say(format!("Имя: {MIN_NAME}–{MAX_NAME} букв, цифр, «_» или «-»"));
                }
                let address = match self.field {
                    0 | 1 if self.profile.address.trim().is_empty() => {
                        self.field = 1;
                        return self.say("Введите адрес сервера или выберите найденный");
                    }
                    0 | 1 => self.profile.address.trim().to_string(),
                    i => match &servers[i - 2] {
                        (_, v) if *v > VERSION => return self.say("Сервер новее: обновите свою игру"),
                        (_, v) if *v < VERSION => {
                            return self.say("У сервера старая версия: его хозяину нужно обновить игру");
                        }
                        (address, _) => address.clone(),
                    },
                };
                self.me = 0;
                self.connecting = Some(address);
            }
            _ => match self.field {
                0 => edit(&mut self.profile.name, code, MAX_NAME),
                1 => edit(&mut self.profile.address, code, MAX_ADDRESS),
                _ => {}
            },
        }
    }

    fn lobby_key(&mut self, code: KeyCode) {
        let n = self.lobby.rooms.len().max(1);
        match code {
            KeyCode::Esc => self.disconnect(),
            KeyCode::Up => self.lobby.selected = (self.lobby.selected + n - 1) % n,
            KeyCode::Down => self.lobby.selected = (self.lobby.selected + 1) % n,
            KeyCode::Tab => self.open_chat(false),
            KeyCode::Left | KeyCode::Right => {
                if self.lobby.rooms.get(self.lobby.selected).is_some_and(|r| r.mode.has_teams()) {
                    self.cycle_team(code);
                }
            }
            KeyCode::Enter => {
                if let Some(id) = self.lobby.rooms.get(self.lobby.selected).map(|r| r.id) {
                    self.send(ClientMsg::JoinRoom(id));
                }
            }
            KeyCode::Char(c) => match latin(c) {
                't' => self.open_chat(false),
                'q' => self.cycle_class(),
                'n' => self.open_create(),
                _ => {}
            },
            _ => {}
        }
    }

    fn open_create(&mut self) {
        self.send(ClientMsg::ListMaps);
        // Файл на сервере могли поправить: покажем свежую версию.
        self.lobby.previews.retain(|k, _| !matches!(k, MapRef::Server(_)));
        let mut local = vec![];
        let own = crate::profile::dir().map(|d| d.join("maps"));
        for dir in [Some(maps_dir()), own].into_iter().flatten() {
            let (maps, errors) = load_dir(&dir);
            local.extend(maps);
            if let Some(e) = errors.first() {
                self.say(format!("Карта не загружена: {e}"));
            }
        }
        self.lobby.create = Some(NewRoom {
            field: 0,
            name: format!("Бой {}", self.name),
            mode: 0,
            fill: 8,
            own: false,
            editor: None,
            map: Size::default_for(Mode::ALL[0]) as usize,
            local,
        });
    }

    /// Карта, на которую смотрит игрок: в окне создания или в списке комнат.
    /// Для случайной показывать нечего: она появится только в начале раунда.
    fn preview_ref(&self) -> Option<MapRef> {
        if let Some(c) = &self.lobby.create {
            let mut maps = self.map_choices(c);
            return match maps.swap_remove(c.map.min(maps.len() - 1)).choice {
                MapChoice::Server(name) => Some(MapRef::Server(name)),
                _ => None,
            };
        }
        let r = self.lobby.rooms.get(self.lobby.selected)?;
        Some(MapRef::Room { room: r.id, version: r.map_version })
    }

    fn ask_preview(&mut self, now: Instant) {
        let Some(of) = self.preview_ref() else { return };
        self.lobby.asked.retain(|_, t| t.elapsed() < Duration::from_secs(3));
        if !self.lobby.previews.contains_key(&of) && !self.lobby.asked.contains_key(&of) {
            self.lobby.asked.insert(of.clone(), now);
            self.send(ClientMsg::Preview(of));
        }
    }

    /// Карта выбранной комнаты.
    pub fn room_preview(&self) -> Option<&MapData> {
        let r = self.lobby.rooms.get(self.lobby.selected)?;
        self.lobby.previews.get(&MapRef::Room { room: r.id, version: r.map_version })
    }

    /// Карта, выбранная в окне создания комнаты.
    pub fn new_room_preview(&self, choice: &MapChoice) -> Option<MapData> {
        match choice {
            MapChoice::Random(_) => None,
            MapChoice::Server(name) => self.lobby.previews.get(&MapRef::Server(name.clone())).cloned(),
            MapChoice::Custom(map) => Some(MapData { points: map.points_or_auto(), ..map.clone() }),
        }
    }

    /// Карты, подходящие режиму: случайные, с сервера и свои.
    pub fn map_choices(&self, c: &NewRoom) -> Vec<MapOption> {
        let fits = |flags: bool| flags || Mode::ALL[c.mode] != Mode::Ctf;
        let mut list: Vec<MapOption> = Size::ALL
            .into_iter()
            .map(|s| {
                let (w, h) = s.dims();
                MapOption {
                    title: format!("случайная {} {w}×{h}", s.title()), choice: MapChoice::Random(s)
                }
            })
            .collect();
        list.extend(self.lobby.maps.iter().filter(|m| fits(m.flags)).map(|m| MapOption {
            title: format!("{} {}×{}", m.name, m.w, m.h),
            choice: MapChoice::Server(m.name.clone()),
        }));
        let on_server = |m: &&MapData| self.lobby.maps.iter().any(|s| s.name == m.name);
        list.extend(c.local.iter().filter(|m| fits(m.bases.is_some()) && !on_server(m)).map(|m| MapOption {
            title: format!("{} {}×{} (своя)", m.name, m.w, m.h),
            choice: MapChoice::Custom(m.clone()),
        }));
        list
    }

    fn create_key(&mut self, code: KeyCode) {
        let Some(c) = &self.lobby.create else { return };
        let mut maps = self.map_choices(c);
        let Some(c) = &mut self.lobby.create else { return };
        c.map = c.map.min(maps.len() - 1);
        if let Some(e) = &mut c.editor {
            if !e.key(&mut self.profile.crew, Mode::ALL[c.mode], code) {
                c.editor = None;
            }
            return;
        }
        let modes = Mode::ALL.len();
        match (code, c.field) {
            (KeyCode::Esc, _) => self.lobby.create = None,
            (KeyCode::Up | KeyCode::BackTab, _) => c.field = (c.field + 6) % 7,
            (KeyCode::Down | KeyCode::Tab, _) => c.field = (c.field + 1) % 7,
            (KeyCode::Enter, _) => {
                let map = maps.swap_remove(c.map).choice;
                let (name, mode) = (c.name.clone(), Mode::ALL[c.mode]);
                let bots = crew::bots(&self.profile, c.own, c.fill);
                let msg = ClientMsg::CreateRoom { name, mode, bots, map, rules: Rules::usual(mode) };
                self.send(msg);
            }
            (k @ (KeyCode::Left | KeyCode::Right), 1) => {
                c.mode = (c.mode + if k == KeyCode::Left { modes - 1 } else { 1 }) % modes;
                // Список карт зависит от режима, выбор начинаем заново.
                c.map = Size::default_for(Mode::ALL[c.mode]) as usize;
            }
            (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), 2) => {
                // Пробел открывает список и тогда, когда он уже выбран.
                c.own = !c.own || code == KeyCode::Char(' ');
                if c.own {
                    c.editor = Some(Editor::default());
                    if self.profile.crew.is_empty() {
                        self.profile.crew = crew::usual(self.profile.skill);
                    }
                }
            }
            (KeyCode::Left | KeyCode::Right, 3 | 4) if c.own => {}
            (k @ (KeyCode::Left | KeyCode::Right), 4) => {
                let all = Skill::ALL.len();
                let step = if k == KeyCode::Left { all - 1 } else { 1 };
                self.profile.skill = Skill::ALL[(self.profile.skill as usize + step) % all];
            }
            (KeyCode::Left | KeyCode::Right, 6) if Mode::ALL[c.mode].has_teams() => self.cycle_team(code),
            (KeyCode::Left, 5) => c.map = (c.map + maps.len() - 1) % maps.len(),
            (KeyCode::Right, 5) => c.map = (c.map + 1) % maps.len(),
            (KeyCode::Left, 3) => c.fill = c.fill.saturating_sub(1),
            (KeyCode::Right, 3) => c.fill = (c.fill + 1).min(MAX_FILL),
            (code, 0) => edit(&mut c.name, code, MAX_ROOM_NAME),
            _ => {}
        }
    }

    pub fn menu(&self) -> Option<Menu> {
        self.menu.filter(|(_, since)| since.elapsed() < Menu::WAIT).map(|m| m.0)
    }

    fn toggle_menu(&mut self, menu: Menu) {
        let teams = matches!(&self.screen, Screen::Game(m) if m.mode.has_teams());
        if menu == Menu::Calls && !teams {
            return self.say("Метки работают только в командных режимах");
        }
        self.menu = (self.menu() != Some(menu)).then(|| (menu, Instant::now()));
    }

    /// Клавиша при открытом списке. `false` — она не для него.
    fn menu_key(&mut self, code: KeyCode) -> bool {
        let Some(menu) = self.menu() else { return false };
        let msg = match code {
            KeyCode::Esc => None,
            KeyCode::Char(c) => match (menu, digit(c).and_then(|n| n.checked_sub(1))) {
                (Menu::Calls, Some(n)) => TeamCall::ALL.get(n).copied().map(ClientMsg::Call),
                (Menu::Reactions, Some(n)) => Reaction::ALL.get(n).copied().map(ClientMsg::React),
                _ => return false,
            },
            _ => return false,
        };
        self.menu = None;
        if let Some(msg) = msg {
            self.send(msg);
        }
        true
    }

    fn game_key(&mut self, code: KeyCode) {
        if self.menu_key(code) {
            return;
        }
        match code {
            KeyCode::Esc if self.show_report => self.show_report = false,
            KeyCode::Esc => self.send(ClientMsg::LeaveRoom),
            KeyCode::Char(c) if latin(c) == 'i' => {
                self.show_report = !self.show_report && self.report.is_some()
            }
            KeyCode::Char(c) if latin(c) == 'k' => {
                if let Save::Offer(id, size) = self.save {
                    self.save = Save::Loading(Download::new(id, size));
                }
            }
            KeyCode::Enter => self.open_chat(false),
            KeyCode::Char(c) if latin(c) == 'q' => self.cycle_class(),
            KeyCode::Char(c) if latin(c) == 'f' => self.send(ClientMsg::Build),
            KeyCode::Char(c) if latin(c) == 'g' => self.toggle_menu(Menu::Calls),
            KeyCode::Char(c) if latin(c) == 'r' => self.toggle_menu(Menu::Reactions),
            KeyCode::Char(c) if latin(c) == 'z' => self.profile.zoom = self.profile.zoom.next(),
            KeyCode::Char(c) if latin(c) == 'm' => self.profile.minimap = !self.profile.minimap,
            KeyCode::Char(c) if latin(c) == 't' => {
                let teams = matches!(&self.screen, Screen::Game(m) if m.mode.has_teams());
                self.open_chat(teams);
            }
            _ => {}
        }
    }
}

/// Код ключа, записанного в профиле.
pub fn code_of(key: &str) -> String {
    crypto::key_code(&crypto::from_hex(key).unwrap_or_default())
}

fn edit(s: &mut String, code: KeyCode, max: usize) {
    match code {
        KeyCode::Backspace => {
            s.pop();
        }
        KeyCode::Char(c) if s.chars().count() < max && !c.is_control() => s.push(c),
        _ => {}
    }
}

impl Match {
    fn now(&self) -> f64 {
        self.clock.unwrap_or(self.born.elapsed().as_secs_f64())
    }

    fn compose(&mut self) {
        let Some(map) = &self.map else { return };
        if let Some((frame, fx)) =
            self.smooth.frame(self.clock.unwrap_or(self.born.elapsed().as_secs_f64()), map)
        {
            let now = Instant::now();
            self.trail.update(now, &frame.snap.tanks, &fx);
            self.fx.extend(fx.into_iter().map(|f| (now, f)));
            (self.snap, self.tanks, self.cam) = (Some(frame.snap), frame.tanks, frame.cam);
            if let Some(s) = &self.snap {
                // Свой танк поворачивает сразу, не дожидаясь ответа сервера.
                let near =
                    |t: &&TankView| (t.x + 2 - s.you.cam_x).abs() <= 1 && (t.y + 2 - s.you.cam_y).abs() <= 1;
                let tank = s.tanks.iter().find(near);
                let eye = Eye {
                    at: (s.you.cam_x as i32, s.you.cam_y as i32),
                    up: tank.map_or(s.you.cam_up, |t| t.up),
                    dir: tank.map_or(s.you.cam_dir, |t| t.dir),
                    range: s.you.view as i32,
                };
                let dt = now.duration_since(self.lit_at).as_secs_f32();
                let (eyes, posts) = crate::fog::team_eyes(map, s, eye);
                self.fog.update(map, &eyes, &posts, dt);
                let (dx, dy) = eye.dir.delta();
                let turn = 1.0 - (-dt / LOOK).exp();
                self.look.0 += ((dx * eye.range) as f32 - self.look.0) * turn;
                self.look.1 += ((dy * eye.range) as f32 - self.look.1) * turn;
                self.lit_at = now;
            }
            for (since, v) in self.camera_since.iter_mut().zip([self.cam.0, self.cam.1]) {
                if since.0 != v {
                    *since = (v, now);
                }
            }
        }
    }

    /// Стоит ли камера по оси (0 — x, 1 — y). Оси раздельно: при езде вверх
    /// картинка не должна оставаться смазанной по горизонтали.
    pub fn camera_rests(&self, axis: usize) -> bool {
        self.camera_since[axis].1.elapsed() > Duration::from_millis(70)
    }

    fn on_msg(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Map(mut m) if !m.tiles.is_empty() && m.w as usize * m.h as usize == m.tiles.len() => {
                self.bases = [None; 2];
                self.fog = Fog::default();
                self.trail = Trail::default();
                self.ground.get_mut().unwrap().stale();
                m.name = clean_text(&m.name, MAX_MAP_NAME);
                self.map = Some(m);
            }
            ServerMsg::Tiles(list) => {
                if let Some(map) = &mut self.map {
                    for (i, t) in list {
                        self.fog.stale();
                        self.ground.get_mut().unwrap().stale();
                        if let Some(x) = map.tiles.get_mut(i as usize) {
                            *x = t;
                        }
                    }
                }
            }
            ServerMsg::Snapshot { ack, snap: s } => {
                for f in s.flags.iter().filter(|f| f.home) {
                    if let Some(i) = f.team.index() {
                        self.bases[i] = Some((f.x, f.y));
                    }
                }
                if let Some(map) = &self.map {
                    self.smooth.snapshot(
                        self.clock.unwrap_or(self.born.elapsed().as_secs_f64()),
                        map,
                        ack,
                        s,
                    );
                }
            }
            ServerMsg::Roster(mut r) => {
                r.iter_mut().for_each(|e| e.name = clean_text(&e.name, MAX_TITLE));
                self.roster = r;
            }
            ServerMsg::Feed(e) => {
                self.feed.push_back(e);
                if self.feed.len() > 20 {
                    self.feed.pop_front();
                }
            }
            ServerMsg::Call { id, call, x, y } => {
                self.calls.insert(id, (Instant::now(), call, (x as f32, y as f32)));
            }
            ServerMsg::React { id, reaction, .. } => {
                self.reactions.insert(id, (Instant::now(), reaction));
            }
            _ => {}
        }
    }
}
