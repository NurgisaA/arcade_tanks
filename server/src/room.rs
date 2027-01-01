//! Комната: задача, которая владеет матчем и рассылает его участникам.

use crate::game::{Event, Game, MapSource};
use crate::hub::{pack, Hub, Peer, RoomHandle};
use crate::record::Recorder;
use crate::store::{key, Stat};
use protocol::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{interval, MissedTickBehavior};

/// Сколько тактов пустая комната живёт до удаления.
const EMPTY_GRACE: u32 = 10 * TICK_RATE;
/// Сколько тактов после обрыва связи место ждёт игрока.
const HOLD: u32 = 60 * TICK_RATE;
/// Наблюдатели видят бой с задержкой: живой игрок с вторым окном не узнает позиции в реальном времени.
const WATCH_DELAY: usize = 10 * TICK_RATE as usize;

/// Сколько пауз за раунд может взять одна сторона.
const PAUSES: u8 = 2;
/// Сколько тактов действует голос за паузу.
const VOTE: u32 = 20 * TICK_RATE;

pub enum Cmd {
    Join {
        peer: Peer,
        class: Class,
        team: Team,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Watch {
        peer: Peer,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Leave(u32),
    /// Обрыв связи: игрок не выходил и может вернуться.
    Lost(u32),
    SetClass {
        id: u32,
        class: Class,
    },
    Input {
        id: u32,
        seq: u32,
        dir: Option<Dir>,
        fire: bool,
    },
    Build(u32),
    Chat {
        id: u32,
        team_only: bool,
        text: String,
    },
    React {
        id: u32,
        reaction: Reaction,
    },
    Call {
        id: u32,
        call: TeamCall,
    },
    /// Просят кусок записи.
    Demo {
        id: u32,
        demo: u32,
        from: u32,
    },
}

struct Room {
    hub: Arc<Hub>,
    id: u32,
    name: String,
    game: Game,
    map: Arc<Mutex<Arc<MapData>>>,
    rated: bool,
    rules: Rules,
    /// В общих боях хозяина нет.
    permanent: bool,
    /// Кто начинает раунд; ушёл — право переходит следующему.
    host: Option<u32>,
    /// Голоса за паузу или за её снятие и сколько тактов они ещё действуют.
    votes: BTreeMap<u32, u32>,
    /// Чья сейчас пауза и сколько их взяли красные, синие и бой без команд.
    paused_by: Team,
    breaks: [u8; 3],
    /// Мест для людей.
    seats: usize,
    peers: BTreeMap<u32, Peer>,
    /// Из `peers` — наблюдатели: у них нет танка и места.
    watchers: BTreeSet<u32>,
    /// Снимки для наблюдателей, самые свежие в конце.
    watch_buf: VecDeque<Snapshot>,
    /// Места пропавших: имя и сколько тактов ещё ждать.
    held: BTreeMap<u32, (String, u32)>,
    /// Последнее намерение каждого игрока и число тактов с ним.
    acks: BTreeMap<u32, (u32, u32)>,
    info: Arc<Mutex<RoomInfo>>,
    recorder: Option<Recorder>,
    /// Что разослано за текущий такт: пойдёт в запись.
    news: Vec<ServerMsg>,
    /// Последняя законченная запись и её номер.
    demo: (u32, Vec<u8>),
}

/// Параметры новой комнаты.
pub struct Setup {
    pub name: String,
    pub mode: Mode,
    pub bots: Bots,
    pub source: MapSource,
    pub permanent: bool,
    /// Бои на картах игроков не идут в рейтинг: на них легко подстроить победу.
    pub rated: bool,
    pub rules: Rules,
}

pub fn start(hub: Arc<Hub>, id: u32, setup: Setup) -> RoomHandle {
    let Setup { name, mode, bots, source, permanent, rated, rules } = setup;
    let (tx, mut rx) = mpsc::channel(1024);
    let seed = rand::random();
    let (game, skill) = match &bots {
        Bots::Fill { count, skill } => {
            (Game::new(mode, *count, source, seed).with_skill(*skill), Some(*skill))
        }
        Bots::Exact(crew) => (Game::new(mode, 0, source, seed).with_crew(crew), None),
    };
    let game = game.with_rules(rules.clone());
    // Заказанные боты места не уступают.
    let taken = if skill.is_none() { game.bots() } else { 0 };
    let seats = (rules.seats as usize).min(MAX_SEATS as usize - taken);
    let map = game.map.data();
    let info = Arc::new(Mutex::new(RoomInfo {
        id,
        name: name.clone(),
        mode,
        humans: 0,
        bots: game.bots() as u8,
        skill,
        max: seats as u8,
        playing: false,
        map: map.name.clone(),
        size: (map.w, map.h),
        map_version: 0,
        rated,
        rules: rules.clone(),
    }));
    let map = Arc::new(Mutex::new(Arc::new(map)));
    let mut room = Room {
        map: map.clone(),
        hub,
        id,
        name,
        game,
        rated,
        rules,
        permanent,
        host: None,
        votes: BTreeMap::new(),
        paused_by: Team::Solo,
        breaks: [0; 3],
        seats,
        peers: BTreeMap::new(),
        watchers: BTreeSet::new(),
        watch_buf: VecDeque::new(),
        held: BTreeMap::new(),
        acks: BTreeMap::new(),
        info: info.clone(),
        recorder: None,
        news: vec![],
        demo: (0, vec![]),
    };
    tokio::spawn(async move {
        let mut ticks = interval(Duration::from_micros(1_000_000 / TICK_RATE as u64));
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut empty = 0;
        loop {
            tokio::select! {
                _ = ticks.tick() => {
                    room.expire();
                    if !room.peers.is_empty() {
                        empty = 0;
                        room.tick();
                    } else if !permanent && room.held.is_empty() {
                        empty += 1;
                        if empty > EMPTY_GRACE {
                            break;
                        }
                    }
                }
                Some(cmd) = rx.recv() => room.handle(cmd),
            }
        }
        // Опоздавшие Join получат отказ: их reply уничтожится вместе с rx.
        room.hub.rooms.lock().unwrap().remove(&room.id);
    });
    RoomHandle { tx, info, map }
}

impl Room {
    fn broadcast(&self, msg: &ServerMsg) {
        let bytes = pack(msg);
        for p in self.peers.values() {
            p.send_raw(bytes.clone());
        }
    }

    /// То же, но попадает и в запись боя.
    fn tell(&mut self, msg: ServerMsg) {
        self.broadcast(&msg);
        if self.recorder.is_some() {
            self.news.push(msg);
        }
    }

    /// Живые игроки, без наблюдателей.
    fn players(&self) -> usize {
        self.peers.len() - self.watchers.len()
    }

    fn lobby(&self) -> ServerMsg {
        let host = self.host.and_then(|id| self.peers.get(&id)).map(|p| p.name.clone());
        ServerMsg::Lobby { host, rules: self.rules.clone() }
    }

    /// Хозяин ушёл — право начинать бой переходит тому, кто здесь дольше.
    fn choose_host(&mut self) {
        let here = |id: &u32| self.peers.contains_key(id) && !self.watchers.contains(id);
        if self.permanent || self.host.as_ref().is_some_and(here) {
            return;
        }
        self.host = self.peers.keys().copied().find(here);
        if self.host.is_some() {
            self.broadcast(&self.lobby());
        }
    }

    fn notice(&self, id: u32, text: &str) {
        if let Some(p) = self.peers.get(&id) {
            p.send(&ServerMsg::Notice(text.into()));
        }
    }

    /// Команды из чата; кнопки на странице шлют их же.
    fn command(&mut self, id: u32, text: &str) {
        if self.watchers.contains(&id) {
            return self.notice(id, "Наблюдатель боем не управляет");
        }
        match text.to_lowercase().as_str() {
            "/start" | "/старт" => self.start(id),
            "/pause" | "/пауза" => self.pause(id),
            _ => self.notice(id, "Есть команды /start и /pause"),
        }
    }

    fn start(&mut self, id: u32) {
        let why = if self.host.is_none() {
            "Общий бой начинается сам"
        } else if self.host != Some(id) {
            "Бой начинает создатель комнаты"
        } else if !self.game.is_warmup() {
            "Бой уже идёт"
        } else if !self.game.start() {
            "Нужен хотя бы ещё один участник"
        } else {
            return;
        };
        self.notice(id, why);
    }

    /// Паузу берёт и снимает больше половины своей команды, а в режимах без
    /// команд — больше половины всех.
    fn pause(&mut self, id: u32) {
        let (team, on) = (self.game.team(id), !self.game.is_paused());
        let used = &mut self.breaks[team as usize];
        let why = match on {
            _ if !self.rules.pauses => "В этом бою пауз нет",
            true if !self.game.is_playing() => "Пауза нужна, только когда идёт бой",
            true if *used >= PAUSES => "За этот бой пауз больше нет",
            false if team != self.paused_by => "Паузу снимает команда, которая её взяла",
            _ => "",
        };
        if !why.is_empty() {
            return self.notice(id, why);
        }
        self.votes.insert(id, VOTE);
        let mates: Vec<u32> = (self.peers.keys().copied())
            .filter(|p| !self.watchers.contains(p) && self.game.team(*p) == team)
            .collect();
        let have = mates.iter().filter(|p| self.votes.contains_key(p)).count();
        let need = mates.len() / 2 + 1;
        let by = self.game.name(id);
        if have < need {
            let vote = FeedEvent::PauseVote { by, on, have: have as u8, need: need as u8 };
            return self.broadcast(&ServerMsg::Feed(vote));
        }
        self.votes.clear();
        if on {
            *used += 1;
            self.paused_by = team;
            self.game.pause();
        } else {
            self.game.resume_play();
        }
        self.tell(ServerMsg::Feed(if on { FeedEvent::Paused(by) } else { FeedEvent::Resumed(by) }));
    }

    fn update_info(&self) {
        let mut i = self.info.lock().unwrap();
        i.humans = self.players() as u8;
        i.bots = self.game.bots() as u8;
        i.playing = self.game.is_playing();
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join { peer, class, team, reply } => {
                // Имя подтверждено токеном при входе, поэтому это тот же игрок.
                // Старое соединение могло ещё не заметить обрыва.
                let same = |name: &str| key(name) == key(&peer.name);
                let seat = (self.held.iter().find(|(_, h)| same(&h.0)).map(|(id, _)| *id))
                    .or_else(|| self.peers.values().find(|p| same(&p.name)).map(|p| p.id));
                let full = seat.is_none() && self.players() + self.held.len() >= self.seats;
                if reply.send(if full { Err("Комната заполнена".into()) } else { Ok(()) }).is_err() || full
                {
                    return;
                }
                let joined =
                    ServerMsg::Joined { room: self.id, name: self.name.clone(), mode: self.game.mode };
                peer.send(&joined);
                peer.send(&ServerMsg::Map(self.game.map.data()));
                let news = if let Some(old) = seat {
                    self.held.remove(&old);
                    self.peers.remove(&old);
                    self.acks.remove(&old);
                    self.game.resume(old, peer.id);
                    self.game.set_class(peer.id, class);
                    FeedEvent::Back(peer.name.clone())
                } else {
                    self.game.join(peer.id, peer.name.clone(), class, team);
                    FeedEvent::Joined(peer.name.clone())
                };
                self.broadcast(&ServerMsg::Feed(news));
                let id = peer.id;
                self.peers.insert(id, peer);
                self.choose_host();
                self.peers[&id].send(&self.lobby());
                self.update_info();
            }
            Cmd::Watch { peer, reply } => {
                let open = self.rules.watch;
                let answer =
                    if open { Ok(()) } else { Err("Этот бой смотреть нельзя".into()) };
                if reply.send(answer).is_err() || !open {
                    return;
                }
                peer.send(&ServerMsg::Joined {
                    room: self.id,
                    name: self.name.clone(),
                    mode: self.game.mode,
                });
                peer.send(&ServerMsg::Map(self.game.map.data()));
                peer.send(&ServerMsg::Roster(self.game.roster()));
                peer.send(&self.lobby());
                self.watchers.insert(peer.id);
                self.peers.insert(peer.id, peer);
                self.update_info();
            }
            Cmd::Leave(id) => {
                if self.watchers.remove(&id) {
                    self.peers.remove(&id);
                    return self.update_info();
                }
                if let Some(p) = self.peers.remove(&id) {
                    self.acks.remove(&id);
                    self.game.leave(id);
                    self.broadcast(&ServerMsg::Feed(FeedEvent::Left(p.name)));
                    self.choose_host();
                    self.update_info();
                }
            }
            Cmd::Lost(id) => {
                if self.watchers.remove(&id) {
                    self.peers.remove(&id);
                    return self.update_info();
                }
                if let Some(p) = self.peers.remove(&id) {
                    self.acks.remove(&id);
                    self.game.hold(id);
                    self.held.insert(id, (p.name.clone(), HOLD));
                    self.broadcast(&ServerMsg::Feed(FeedEvent::Lost(p.name)));
                    self.choose_host();
                    self.update_info();
                }
            }
            Cmd::SetClass { id, class } if !self.watchers.contains(&id) => self.game.set_class(id, class),
            Cmd::SetClass { .. } => {}
            Cmd::Input { id, seq, dir, fire } => {
                if self.watchers.contains(&id) {
                    return;
                }
                self.game.input(id, dir, fire);
                self.acks.insert(id, (seq, 0));
            }
            Cmd::Build(id) if !self.watchers.contains(&id) && !self.game.is_paused() => self.game.build(id),
            Cmd::Build(_) => {}
            Cmd::Chat { id, text, .. } if text.starts_with('/') => self.command(id, &text),
            Cmd::Chat { id, team_only, text } => {
                let Some(p) = self.peers.get(&id) else { return };
                let team = self.game.team(id);
                let team_only = team_only && team != Team::Solo;
                let bytes = pack(&ServerMsg::Chat {
                    scope: if team_only { ChatScope::Team } else { ChatScope::Room },
                    from: p.name.clone(),
                    team,
                    text,
                });
                for q in self.peers.values() {
                    if !team_only || self.game.team(q.id) == team {
                        q.send_raw(bytes.clone());
                    }
                }
            }
            Cmd::Demo { id, demo, from } => {
                let Some(p) = self.peers.get(&id) else { return };
                let left = self.demo.1.get(from as usize..).filter(|d| self.demo.0 == demo && !d.is_empty());
                let Some(left) = left else {
                    return p.send(&ServerMsg::Notice("Этой записи на сервере уже нет".into()));
                };
                let data = left[..left.len().min(DEMO_PART)].to_vec();
                p.send(&ServerMsg::DemoPart { id: demo, from, data });
            }
            Cmd::Call { id, call } if !self.watchers.contains(&id) => self.game.call(id, call),
            Cmd::Call { .. } => {}
            Cmd::React { id, reaction } => {
                if let Some(p) = self.peers.get(&id).filter(|_| !self.watchers.contains(&id)) {
                    self.broadcast(&ServerMsg::React { id, name: p.name.clone(), reaction });
                }
            }
        }
    }

    /// Кто не вернулся вовремя, тот вышел. Идёт и в пустой комнате, где бой
    /// стоит на паузе.
    fn expire(&mut self) {
        let mut gone = vec![];
        self.held.retain(|id, (name, left)| {
            *left -= 1;
            if *left == 0 {
                gone.push((*id, std::mem::take(name)));
            }
            *left > 0
        });
        for (id, name) in gone {
            self.game.leave(id);
            self.broadcast(&ServerMsg::Feed(FeedEvent::Left(name)));
            self.update_info();
        }
    }

    fn tick(&mut self) {
        self.game.step();
        self.votes.retain(|_, left| {
            *left -= 1;
            *left > 0
        });
        for (_, ticks) in self.acks.values_mut() {
            *ticks = ticks.saturating_add(1);
        }
        let events = std::mem::take(&mut self.game.events);
        if events.iter().any(|e| matches!(e, Event::RoundStart)) {
            self.recorder = Some(Recorder::default());
            self.breaks = [0; 3];
        }
        let ended = events.iter().any(|e| matches!(e, Event::RoundEnd { .. }));
        for e in events {
            self.on_event(e);
        }
        let tiles = std::mem::take(&mut self.game.changed_tiles);
        if std::mem::take(&mut self.game.map_replaced) {
            let map = self.game.map.data();
            {
                let mut i = self.info.lock().unwrap();
                (i.map, i.size) = (map.name.clone(), (map.w, map.h));
                i.map_version = i.map_version.wrapping_add(1);
                *self.map.lock().unwrap() = Arc::new(map.clone());
            }
            self.tell(ServerMsg::Map(map));
        } else if !tiles.is_empty() {
            self.tell(ServerMsg::Tiles(tiles));
        }
        if std::mem::take(&mut self.game.roster_dirty) {
            self.tell(ServerMsg::Roster(self.game.roster()));
            self.update_info();
        }
        self.send_watch();
        for p in self.peers.values().filter(|p| !self.watchers.contains(&p.id)) {
            if let Some(s) = self.game.snapshot(p.id) {
                p.send_snapshot(self.acks.get(&p.id).copied().unwrap_or_default(), s);
            }
        }
        if let Some(r) = &mut self.recorder {
            r.frame(&self.game, std::mem::take(&mut self.news));
        }
        if ended {
            self.finish_round();
        }
    }

    /// Наблюдателям — снимок, которому уже `WATCH_DELAY` тактов.
    fn send_watch(&mut self) {
        if self.watchers.is_empty() {
            self.watch_buf.clear();
            return;
        }
        if let Some(s) = self.game.watch_snapshot() {
            self.watch_buf.push_back(s);
        }
        while self.watch_buf.len() > WATCH_DELAY {
            let Some(old) = self.watch_buf.pop_front() else { break };
            for id in &self.watchers {
                if let Some(p) = self.peers.get(id) {
                    p.send_snapshot((0, 0), old.clone());
                }
            }
        }
    }

    /// Итоги боя всем, запись — тому, кто попросит.
    fn finish_round(&mut self) {
        let Some(report) = self.game.report() else { return };
        let file = self.recorder.take().and_then(|r| r.finish(&self.game, report.clone()));
        self.demo = (self.demo.0.wrapping_add(1), file.unwrap_or_default());
        let demo = (!self.demo.1.is_empty()).then_some((self.demo.0, self.demo.1.len() as u32));
        self.broadcast(&ServerMsg::Report { report, demo });
    }

    /// Рейтинг растёт только в игре против людей: ботов «фармить» нельзя.
    fn on_event(&mut self, e: Event) {
        // Пропавший тоже считается: обрывом от поражения не уйти.
        let human = |id: u32| {
            let held = || self.held.get(&id).map(|h| h.0.as_str());
            self.peers.get(&id).map(|p| p.name.as_str()).or_else(held)
        };
        let add = |name: &str, stat: Stat| {
            if self.rated {
                self.hub.store.add(name, stat);
            }
        };
        let feed = self.game.feed(&e);
        match e {
            Event::Kill { killer, victim } => {
                if let (Some(k), Some(v)) = (killer.and_then(human), human(victim)) {
                    add(k, Stat::Kill);
                    add(v, Stat::Death);
                }
            }
            Event::FlagCaptured { by, .. } => {
                if let (Some(p), true) = (human(by), self.game.has_human_enemy(by)) {
                    add(p, Stat::Capture);
                }
            }
            Event::PointTaken { by, first, .. } => {
                if let (Some(p), true) = (human(by), first && self.game.has_human_enemy(by)) {
                    add(p, Stat::Point);
                }
            }
            Event::Call { by, call, pos } => {
                let bytes = pack(&ServerMsg::Call { id: by, call, x: pos.0 as i16, y: pos.1 as i16 });
                let team = self.game.team(by);
                for p in self
                    .peers
                    .values()
                    .filter(|p| self.game.team(p.id) == team && !self.watchers.contains(&p.id))
                {
                    p.send_raw(bytes.clone());
                }
            }
            Event::Denied { id, why } => {
                if let Some(p) = self.peers.get(&id) {
                    p.send(&ServerMsg::Notice(why.into()));
                }
            }
            Event::RoundEnd { winners, participants } => {
                for id in participants {
                    if let (Some(p), true) = (human(id), self.game.has_human_enemy(id)) {
                        add(p, Stat::Game);
                        if winners.contains(&id) {
                            add(p, Stat::Win);
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(feed) = feed {
            self.tell(ServerMsg::Feed(feed));
        }
    }
}
