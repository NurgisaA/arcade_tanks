//! Проверки через настоящий TCP: так сервер видит честных и нечестных клиентов.

use protocol::crypto::{Opener, Sealer};
use protocol::*;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use tanks_server::{Config, Server};

fn start(tag: &str) -> SocketAddr {
    start_with(tag, false)
}

fn start_with(tag: &str, discovery: bool) -> SocketAddr {
    let data = std::env::temp_dir().join(format!("tanks-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let cfg = Config {
                bind: ([127, 0, 0, 1], 0).into(),
                data,
                maps: concat!(env!("CARGO_MANIFEST_DIR"), "/../maps").into(),
                bots: 0,
                discovery,
                ..Config::default()
            };
            let s = Server::bind(cfg).await.unwrap();
            tx.send(s.local_addr().unwrap()).unwrap();
            s.run(std::future::pending()).await.unwrap();
        })
    });
    rx.recv().unwrap()
}

struct Client(TcpStream, Sealer, Opener);

impl Client {
    fn raw(addr: SocketAddr) -> Self {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        let mut s = s;
        let (sealer, opener, _) = crypto::connect(&mut s).unwrap();
        Self(s, sealer, opener)
    }
    fn hello(addr: SocketAddr, name: &str, token: Option<String>) -> (Self, ServerMsg) {
        let mut c = Self::raw(addr);
        c.send(ClientMsg::Hello { version: VERSION, name: name.into(), token });
        let m = c.recv();
        (c, m)
    }
    fn login(addr: SocketAddr, name: &str) -> Self {
        let (c, m) = Self::hello(addr, name, None);
        assert!(matches!(m, ServerMsg::Welcome { token: Some(_), .. }), "{m:?}");
        c
    }
    fn send(&mut self, m: ClientMsg) {
        self.1.write(&mut self.0, &m).unwrap();
    }
    fn recv(&mut self) -> ServerMsg {
        self.2.read(&mut self.0).unwrap()
    }
    fn until<T>(&mut self, mut f: impl FnMut(ServerMsg) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(12);
        while Instant::now() < end {
            if let Some(v) = f(self.recv()) {
                return v;
            }
        }
        panic!("не дождались сообщения");
    }
    fn room(&mut self, mode: Mode) -> u32 {
        self.send(ClientMsg::ListRooms);
        self.until(|m| match m {
            ServerMsg::Rooms(r) => r.iter().find(|r| r.mode == mode).map(|r| r.id),
            _ => None,
        })
    }
    /// Ждёт, пока список подключённых не станет таким: имена и комнаты.
    fn sees(&mut self, want: &[(&str, Option<u32>)]) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            self.send(ClientMsg::ListRooms);
            let got = self.until(|m| match m {
                ServerMsg::Online { players, total } => {
                    assert_eq!(players.len(), total as usize);
                    Some(players)
                }
                _ => None,
            });
            if got.iter().map(|p| (p.name.as_str(), p.room)).eq(want.iter().copied()) {
                return;
            }
            assert!(Instant::now() < end, "ждали {want:?}, пришло {got:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn enter(&mut self, mode: Mode) {
        let id = self.room(mode);
        self.send(ClientMsg::JoinRoom(id));
        self.until(|m| matches!(m, ServerMsg::Map(_)).then_some(()));
    }
    fn closed(&mut self) -> bool {
        let mut buf = [0; 4096];
        loop {
            match self.0.read(&mut buf) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(e) => return e.kind() == std::io::ErrorKind::ConnectionReset,
            }
        }
    }
}

#[test]
fn name_is_protected_by_token() {
    let addr = start("token");
    let (_c, m) = Client::hello(addr, "Алиса", None);
    let ServerMsg::Welcome { token: Some(token), .. } = m else { panic!("{m:?}") };
    for bad in [None, Some("x".to_string())] {
        assert!(matches!(Client::hello(addr, "аЛИСА", bad).1, ServerMsg::Fatal(_)));
    }
    assert!(matches!(Client::hello(addr, "Алиса", Some(token)).1, ServerMsg::Welcome { token: None, .. }));
    assert!(matches!(Client::hello(addr, "a\x1b[2J", None).1, ServerMsg::Fatal(_)));
}

/// Список подключённых: кто где, без ушедших и пропавших.
#[test]
fn lobby_shows_who_is_online() {
    let addr = start("online");
    let mut a = Client::login(addr, "Алиса");
    let mut b = Client::login(addr, "Борис");
    // Сам игрок всегда первый.
    b.sees(&[("Борис", None), ("Алиса", None)]);
    a.sees(&[("Алиса", None), ("Борис", None)]);

    let room = b.room(Mode::Ffa);
    b.enter(Mode::Ffa);
    a.sees(&[("Алиса", None), ("Борис", Some(room))]);
    b.send(ClientMsg::LeaveRoom);
    a.sees(&[("Алиса", None), ("Борис", None)]);

    // Место в комнате ждёт пропавшего, но подключённым он не считается.
    b.enter(Mode::Ffa);
    a.sees(&[("Алиса", None), ("Борис", Some(room))]);
    drop(b);
    a.sees(&[("Алиса", None)]);
}

#[test]
fn malformed_and_oversized_frames_disconnect() {
    let addr = start("garbage");
    for bytes in [&[255u8, 255, 0][..], &[3, 0, 99, 99, 99][..]] {
        let mut c = Client::login(addr, if bytes[0] == 255 { "big" } else { "junk" });
        c.0.write_all(bytes).unwrap();
        assert!(c.closed());
    }
    // Верно зашифрованный мусор — тоже не повод падать.
    let mut c = Client::login(addr, "junk2");
    let junk = c.1.seal(&[99; 30]).unwrap();
    c.0.write_all(&junk).unwrap();
    assert!(c.closed());
    Client::login(addr, "alive"); // сервер продолжает работать
}

#[test]
fn flood_is_kicked() {
    let addr = start("flood");
    let mut c = Client::login(addr, "flooder");
    let one = encode(&ClientMsg::Input { seq: 1, dir: Some(Dir::Up), fire: true }).unwrap();
    let many: Vec<u8> = (0..5000).flat_map(|_| c.1.seal(&one[2..]).unwrap()).collect();
    let _ = c.0.write_all(&many);
    assert!(c.closed());
}

#[test]
fn chat_is_sanitized_and_team_chat_is_private() {
    let addr = start("chat");
    let mut all: Vec<Client> = (0..3).map(|i| Client::login(addr, &format!("p{i}"))).collect();
    all[0].send(ClientMsg::Chat { team_only: false, text: "\x1b]0;hack\x07привет".into() });
    let text = all[1].until(|m| match m {
        ServerMsg::Chat { scope: ChatScope::Lobby, text, .. } => Some(text),
        _ => None,
    });
    assert_eq!(text, "]0;hackпривет");

    // p0 и p2 — красные, p1 — синий.
    for c in &mut all {
        c.enter(Mode::Teams);
    }
    all[0].send(ClientMsg::Chat { team_only: true, text: "секрет".into() });
    all[0].send(ClientMsg::React(Reaction::Fire));
    let mut heard = |i: usize| {
        let mut secret = false;
        all[i].until(|m| match m {
            ServerMsg::Chat { text, .. } => {
                secret |= text == "секрет";
                None
            }
            ServerMsg::React { reaction: Reaction::Fire, .. } => Some(()),
            _ => None,
        });
        secret
    };
    assert!(heard(2));
    assert!(!heard(1), "противник прочитал командный чат");
}

#[test]
fn only_intents_move_the_tank() {
    let addr = start("move");
    let mut c = Client::login(addr, "driver");
    c.enter(Mode::Ffa);
    let pos = |c: &mut Client| {
        c.until(|m| match m {
            ServerMsg::Snapshot { snap: s, .. } => Some((s.tick, s.you.cam_x, s.you.cam_y)),
            _ => None,
        })
    };
    let a = pos(&mut c);
    for d in Dir::ALL {
        c.send(ClientMsg::Input { seq: 1, dir: Some(d), fire: false });
        std::thread::sleep(Duration::from_millis(400));
        c.send(ClientMsg::Input { seq: 1, dir: None, fire: false });
    }
    let mut last = a;
    let mut moved = false;
    while last.0 < a.0 + 40 {
        let p = pos(&mut c);
        let step = (p.1 - last.1).abs() + (p.2 - last.2).abs();
        assert!(step as u32 <= p.0 - last.0, "прыжок: {last:?} -> {p:?}");
        moved |= step > 0;
        last = p;
    }
    assert!(moved);
}

#[test]
fn custom_maps_are_checked_and_played() {
    let addr = start("maps");
    let mut c = Client::login(addr, "host");
    c.send(ClientMsg::ListMaps);
    let maps = c.until(|m| if let ServerMsg::Maps(l) = m { Some(l) } else { None });
    assert!(maps.iter().any(|m| m.name == "Крепости" && m.flags));

    let (w, h) = (20u16, 14u16);
    let good = MapData { name: "Моя".into(), w, h, tiles: vec![Tile::Floor; 280], ..Default::default() };
    let create = |mode, map| ClientMsg::CreateRoom {
        name: "x".into(),
        mode,
        bots: Bots::Fill { count: 0, skill: Skill::Hard },
        map,
        rules: Rules::usual(mode),
    };
    let bad = [
        create(Mode::Ffa, MapChoice::Custom(MapData { w: 60000, ..good.clone() })),
        create(Mode::Ctf, MapChoice::Custom(good.clone())),
        create(Mode::Ffa, MapChoice::Server("../../etc/passwd".into())),
    ];
    for m in bad {
        c.send(m);
        c.until(|m| match m {
            ServerMsg::Notice(_) => Some(()),
            ServerMsg::Joined { .. } => panic!("плохая карта принята"),
            _ => None,
        });
    }
    // Лимит на создание комнат: ждём, пока восстановится.
    std::thread::sleep(Duration::from_secs(11));
    c.send(create(Mode::Ffa, MapChoice::Custom(good.clone())));
    let got = c.until(|m| if let ServerMsg::Map(d) = m { Some(d) } else { None });
    assert_eq!((got.name, got.w, got.h, got.tiles), (good.name, w, h, good.tiles));
    c.send(ClientMsg::ListRooms);
    let rooms = c.until(|m| if let ServerMsg::Rooms(r) = m { Some(r) } else { None });
    assert!(rooms.iter().any(|r| r.map == "Моя" && !r.rated && r.skill == Some(Skill::Hard)));

    // Превью: карта комнаты и карта сервера, без входа в игру.
    let room = rooms.iter().find(|r| r.map == "Моя").unwrap().id;
    let mut guest = Client::login(addr, "guest");
    for of in [MapRef::Room { room, version: 999 }, MapRef::Server("Крепости".into())] {
        guest.send(ClientMsg::Preview(of));
        let map = guest.until(|m| if let ServerMsg::Preview { map, .. } = m { Some(map) } else { None });
        assert!(["Моя", "Крепости"].contains(&map.name.as_str()) && map.validate().is_ok());
    }
    // Частые запросы отбрасываются: превью намного тяжелее запроса.
    for _ in 0..60 {
        guest.send(ClientMsg::Preview(MapRef::Server("Крепости".into())));
    }
    guest.send(ClientMsg::Ping(1));
    let mut got = 0;
    guest.until(|m| match m {
        ServerMsg::Preview { .. } => {
            got += 1;
            None
        }
        ServerMsg::Pong(1) => Some(()),
        _ => None,
    });
    assert!(got <= 20, "отдано {got}");
}

/// Самая большая карта помещается в лимит кадра.
#[test]
fn largest_map_fits_the_frame() {
    let (w, h) = (*MAP_W.end(), *MAP_H.end());
    let tiles = vec![Tile::Floor; w as usize * h as usize];
    let map = MapData {
        name: "щ".repeat(MAX_MAP_NAME),
        w,
        h,
        tiles,
        bases: Some([(0, 0), (w - 1, h - 1)]),
        points: vec![],
        high: vec![true; w as usize * h as usize],
        spawns: [(); 3].map(|_| vec![(w - 1, h - 1); MAX_SPAWNS]),
        vision: None,
    };
    let msg = ClientMsg::CreateRoom {
        name: "щ".repeat(MAX_ROOM_NAME),
        mode: Mode::Ctf,
        bots: Bots::Fill { count: 9, skill: Skill::Normal },
        map: MapChoice::Custom(map),
        rules: Rules::usual(Mode::Ctf),
    };
    assert!(encode(&msg).unwrap().len() - 2 <= MAX_CLIENT_FRAME);
}

/// Бой начинает хозяин комнаты, а паузу в команде решает большинство.
#[test]
fn host_starts_and_team_votes_for_a_pause() {
    let addr = start("host");
    let (mut a, mut b) = (Client::login(addr, "host"), Client::login(addr, "guest"));
    let notice = |m: ServerMsg| match m {
        ServerMsg::Notice(n) => Some(n),
        _ => None,
    };
    let say = |p: &mut Client, text: &str| {
        p.send(ClientMsg::Chat { team_only: false, text: text.into() });
    };
    a.send(ClientMsg::SetTeam(Team::Red));
    b.send(ClientMsg::SetTeam(Team::Red));
    let crew = vec![BotSpec { team: Team::Blue, ..BotSpec::default() }];
    a.send(ClientMsg::CreateRoom {
        name: "Свой".into(),
        mode: Mode::Teams,
        bots: Bots::Exact(crew),
        map: MapChoice::Random(Size::Small),
        rules: Rules { manual: true, seats: 200, ..Rules::usual(Mode::Teams) },
    });
    let room = a.until(|m| match m {
        ServerMsg::Joined { room, .. } => Some(room),
        _ => None,
    });
    let (host, rules) = a.until(|m| match m {
        ServerMsg::Lobby { host: Some(h), rules } => Some((h, rules)),
        _ => None,
    });
    assert_eq!((host.as_str(), rules.seats), ("host", MAX_SEATS));
    b.send(ClientMsg::JoinRoom(room));
    b.until(|m| matches!(m, ServerMsg::Lobby { .. }).then_some(()));
    say(&mut b, "/start");
    assert!(b.until(notice).contains("создатель"));
    let phase =
        |m: &ServerMsg, want: Phase| matches!(m, ServerMsg::Snapshot { snap, .. } if snap.phase == want);
    a.until(|m| phase(&m, Phase::Waiting).then_some(()));
    say(&mut a, "/start");
    a.until(|m| phase(&m, Phase::Playing).then_some(()));
    // Из двоих нужны оба.
    say(&mut a, "/pause");
    let votes = b.until(|m| match m {
        ServerMsg::Feed(FeedEvent::PauseVote { have, need, .. }) => Some((have, need)),
        _ => None,
    });
    assert_eq!(votes, (1, 2));
    say(&mut b, "/pause");
    let paused = |m: ServerMsg| match m {
        ServerMsg::Snapshot { snap, .. } if snap.paused > 0 => Some(snap.time_left),
        _ => None,
    };
    let left = a.until(paused);
    for _ in 0..40 {
        assert_eq!(a.until(paused), left, "на паузе время стоит");
    }
    // Хозяин ушёл — начинать теперь может второй.
    a.send(ClientMsg::LeaveRoom);
    b.until(|m| matches!(m, ServerMsg::Lobby { host: Some(h), .. } if h == "guest").then_some(()));
    say(&mut b, "/pause");
    b.until(|m| matches!(m, ServerMsg::Snapshot { snap, .. } if snap.paused == 0).then_some(()));
}

/// Блок ставит сервер и рассылает всем; сколько ни проси, быстрее не выйдет.
#[test]
fn blocks_are_built_by_the_server() {
    let addr = start("build");
    let mut a = Client::login(addr, "builder");
    let mut b = Client::login(addr, "watcher");
    // Пустая карта: строить можно везде.
    let map = MapData {
        name: "Пусто".into(),
        w: 20,
        h: 14,
        tiles: vec![Tile::Floor; 20 * 14],
        bases: None,
        points: vec![],
        ..Default::default()
    };
    a.send(ClientMsg::CreateRoom {
        name: "Стройка".into(),
        mode: Mode::Ffa,
        bots: Bots::Fill { count: 0, skill: Skill::Normal },
        map: MapChoice::Custom(map),
        rules: Rules { warmup: 5, ..Rules::usual(Mode::Ffa) },
    });
    a.until(|m| matches!(m, ServerMsg::Map(_)).then_some(()));
    let room = {
        a.send(ClientMsg::ListRooms);
        a.until(|m| match m {
            ServerMsg::Rooms(r) => r.iter().find(|r| r.map == "Пусто").map(|r| r.id),
            _ => None,
        })
    };
    b.send(ClientMsg::JoinRoom(room));
    b.until(|m| matches!(m, ServerMsg::Map(_)).then_some(()));
    // Чтобы перед танком точно было место, едем к левому краю и разворачиваемся.
    a.send(ClientMsg::Input { seq: 1, dir: Some(Dir::Left), fire: false });
    std::thread::sleep(Duration::from_secs(6));
    a.send(ClientMsg::Input { seq: 2, dir: Some(Dir::Right), fire: false });
    std::thread::sleep(Duration::from_millis(100));
    a.send(ClientMsg::Input { seq: 3, dir: None, fire: false });
    let brick = |m: ServerMsg| match m {
        ServerMsg::Tiles(t) => t.iter().any(|(_, t)| *t == Tile::Brick).then_some(()),
        _ => None,
    };
    let asked = Instant::now();
    for _ in 0..10 {
        a.send(ClientMsg::Build);
    }
    a.until(brick);
    assert!(asked.elapsed() >= Duration::from_millis(900));
    b.until(brick);
}

/// Друзья выбирают одну команду и попадают в неё вместе.
#[test]
fn a_player_joins_the_chosen_team() {
    let addr = start("team");
    let mut a = Client::login(addr, "friend");
    // Без просьбы первый попал бы к красным.
    a.send(ClientMsg::SetTeam(Team::Blue));
    a.enter(Mode::Teams);
    let team = a.until(|m| match m {
        ServerMsg::Roster(r) => r.iter().find(|e| e.name == "friend").map(|e| e.team),
        _ => None,
    });
    assert_eq!(team, Team::Blue);
}

/// Обрыв связи: танк ждёт хозяина, а чужой на его место не сядет.
#[test]
fn a_dropped_player_returns_to_the_same_tank() {
    let addr = start("return");
    let mut stays = Client::login(addr, "stays");
    stays.enter(Mode::Teams);
    let (mut gone, m) = Client::hello(addr, "gone", None);
    let ServerMsg::Welcome { id: old, token: Some(token), .. } = m else { panic!("{m:?}") };
    let room = gone.room(Mode::Teams);
    gone.send(ClientMsg::JoinRoom(room));
    fn seat(c: &mut Client, name: &'static str) -> RosterEntry {
        c.until(|m| match m {
            ServerMsg::Roster(r) => r.into_iter().find(|e| e.name == name),
            _ => None,
        })
    }
    let before = seat(&mut gone, "gone");
    assert_eq!(before.id, old);

    drop(gone); // без LeaveRoom
    stays.until(|m| matches!(m, ServerMsg::Feed(FeedEvent::Lost(n)) if n == "gone").then_some(()));
    assert!(seat(&mut stays, "gone").away);

    // Без токена под этим именем не войти, а чужое имя получает новый танк.
    assert!(matches!(Client::hello(addr, "gone", None).1, ServerMsg::Fatal(_)));
    let (mut back, m) = Client::hello(addr, "gone", Some(token.clone()));
    let ServerMsg::Welcome { id: new, .. } = m else { panic!("{m:?}") };
    back.send(ClientMsg::JoinRoom(room));
    stays.until(|m| matches!(m, ServerMsg::Feed(FeedEvent::Back(n)) if n == "gone").then_some(()));
    let after = seat(&mut back, "gone");
    assert_eq!((after.id, after.team, after.away), (new, before.team, false));

    // Новый вход при ещё живом старом соединении: танк один, хозяин — новый.
    let (mut again, m) = Client::hello(addr, "gone", Some(token));
    let ServerMsg::Welcome { id: third, .. } = m else { panic!("{m:?}") };
    again.send(ClientMsg::JoinRoom(room));
    again.until(|m| match m {
        ServerMsg::Roster(r) => {
            let mine: Vec<_> = r.iter().filter(|e| e.name == "gone").collect();
            (mine.len() == 1 && mine[0].id == third && !mine[0].away).then_some(())
        }
        _ => None,
    });
    // Обычный выход места не держит.
    again.send(ClientMsg::LeaveRoom);
    stays.until(|m| matches!(m, ServerMsg::Feed(FeedEvent::Left(n)) if n == "gone").then_some(()));
}

/// Метку видит команда, но не противник; сыпать метками нельзя.
#[test]
fn calls_reach_only_the_team() {
    let addr = start("calls");
    // Первый и третий — красные, второй — синий.
    let mut all: Vec<Client> = (0..3).map(|i| Client::login(addr, &format!("c{i}"))).collect();
    for c in &mut all {
        c.enter(Mode::Teams);
    }
    all[0].until(|m| matches!(m, ServerMsg::Snapshot { snap, .. } if snap.you.alive).then_some(()));
    for _ in 0..20 {
        all[0].send(ClientMsg::Call(TeamCall::Help));
    }
    std::thread::sleep(Duration::from_millis(300));
    all[0].send(ClientMsg::Chat { team_only: false, text: "конец".into() });
    let heard: Vec<usize> = all
        .iter_mut()
        .map(|c| {
            let mut n = 0;
            c.until(|m| match m {
                ServerMsg::Call { call: TeamCall::Help, .. } => {
                    n += 1;
                    None
                }
                ServerMsg::Chat { .. } => Some(()),
                _ => None,
            });
            n
        })
        .collect();
    assert_eq!(heard[1], 0);
    assert!((1..=4).contains(&heard[2]) && heard[0] == heard[2], "{heard:?}");
}

/// Прослушка между клиентом и сервером не видит ни имени, ни токена, ни чата,
/// а клиент без шифрования получает понятный отказ.
#[test]
fn traffic_is_unreadable_and_plain_clients_are_refused() {
    let addr = start("crypto");
    let spy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let via = spy.local_addr().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let (a, _) = spy.accept().unwrap();
        let b = TcpStream::connect(addr).unwrap();
        for (mut from, mut to) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    log.lock().unwrap().extend(&buf[..n]);
                    if to.write_all(&buf[..n]).is_err() {
                        return;
                    }
                }
            });
        }
    });
    let (mut c, m) = Client::hello(via, "visible-name", None);
    let ServerMsg::Welcome { token: Some(token), .. } = m else { panic!("{m:?}") };
    c.send(ClientMsg::Chat { team_only: false, text: "visible-chat".into() });
    c.until(|m| matches!(m, ServerMsg::Chat { .. }).then_some(()));
    let seen = seen.lock().unwrap();
    assert!(seen.len() > 200);
    for secret in ["visible-name", "visible-chat", token.as_str()] {
        assert!(!seen.windows(secret.len()).any(|w| w == secret.as_bytes()), "видно: {secret}");
    }

    let mut old = TcpStream::connect(addr).unwrap();
    let hello = ClientMsg::Hello { version: 9, name: "old".into(), token: None };
    old.write_all(&encode(&hello).unwrap()).unwrap();
    let mut answer = vec![];
    let _ = old.read_to_end(&mut answer);
    assert!(matches!(decode(&answer[2..]).unwrap(), ServerMsg::Fatal(t) if t.contains("обновите")));
}

/// Игровой порт любой, а поиск всё равно находит сервер и узнаёт этот порт.
#[test]
fn search_finds_a_server_on_any_port() {
    let addr = start_with("search", true);
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    // Рядом могут отвечать и другие серверы этого компьютера.
    while Instant::now() < end {
        for port in SEARCH_PORTS {
            let _ = s.send_to(&probe_packet(), ("127.0.0.1", port));
        }
        let mut buf = [0; 256];
        while let Ok((n, _)) = s.recv_from(&mut buf) {
            if ServerAd::from_bytes(&buf[..n]).is_some_and(|ad| ad.port == addr.port()) {
                return;
            }
        }
    }
    panic!("сервер не нашёлся");
}

/// Заказанный состав ботов: ровно он, и с приходом игрока не меняется.
#[test]
fn a_room_gets_exactly_the_ordered_bots() {
    let addr = start("crew");
    let mut a = Client::login(addr, "boss");
    a.send(ClientMsg::SetTeam(Team::Red));
    let bot = |team, skill, class| BotSpec { team, skill, class };
    let crew = vec![
        bot(Team::Red, Skill::Neuro, Some(Class::Sniper)),
        bot(Team::Red, Skill::Easy, Some(Class::Assault)),
        bot(Team::Red, Skill::Hard, None),
        bot(Team::Blue, Skill::Neuro, Some(Class::Medium)),
    ];
    let map = MapChoice::Random(Size::Small);
    a.send(ClientMsg::CreateRoom {
        name: "x".into(),
        mode: Mode::Ctf,
        bots: Bots::Exact(crew),
        map,
        rules: Rules::usual(Mode::Ctf),
    });
    let list = a.until(|m| match m {
        ServerMsg::Roster(r) if r.iter().any(|e| !e.bot) => Some(r.clone()),
        _ => None,
    });
    let count = |team, tag: &str| list.iter().filter(|e| e.team == team && e.name.starts_with(tag)).count();
    assert_eq!((list.len(), count(Team::Red, "[AI]"), count(Team::Red, "[BOT]")), (5, 1, 2));
    assert_eq!((count(Team::Blue, "[AI]"), count(Team::Red, "boss")), (1, 1));
    assert!(list
        .iter()
        .any(|e| e.name.starts_with("[AI]") && e.class == Class::Sniper && e.team == Team::Red));
}
