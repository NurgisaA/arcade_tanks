//! Обслуживание одного клиента. Всё, что он прислал, считается недостоверным.

use crate::hub::{Hub, Peer, OUT_QUEUE};
use crate::room::{Cmd, Setup};
use crate::web;
use protocol::crypto::{accept, Opener, Sealer, FIRST_LEN, OVERHEAD};
use protocol::*;
use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::time::timeout;

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Клиент шлёт Ping каждые 2 секунды, так что молчание — это обрыв.
const IDLE_TIMEOUT: Duration = Duration::from_secs(12);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Сколько лишних сообщений прощаем до отключения.
const MAX_VIOLATIONS: u32 = 500;

/// Ограничитель частоты («дырявое ведро»).
struct Limiter {
    tokens: f32,
    burst: f32,
    per_sec: f32,
    last: Instant,
}

impl Limiter {
    fn new(per_sec: f32, burst: f32) -> Self {
        Self { tokens: burst, burst, per_sec, last: Instant::now() }
    }
    fn allow(&mut self) -> bool {
        let now = Instant::now();
        let gained = now.duration_since(self.last).as_secs_f32() * self.per_sec;
        self.tokens = (self.tokens + gained).min(self.burst);
        self.last = now;
        let ok = self.tokens >= 1.0;
        if ok {
            self.tokens -= 1.0;
        }
        ok
    }
}

/// Откуда читаем: сокет игры или мост к браузеру.
trait Input: AsyncRead + Unpin + Send {}
impl<T: AsyncRead + Unpin + Send> Input for T {}

/// Рукопожатие. До него сервер ничего не принимает и не отправляет открыто.
/// `start` — первые два байта разговора.
async fn secure(
    hub: &Hub,
    start: [u8; 2],
    r: &mut impl Input,
    w: &mut (impl AsyncWrite + Unpin),
) -> io::Result<(Sealer, Opener)> {
    if u16::from_le_bytes(start) as usize != FIRST_LEN {
        // Так начинает разговор клиент до появления шифрования.
        let text = "Сервер шифрует соединение: обновите игру".into();
        let _ = w.write_all(&encode(&ServerMsg::Fatal(text))?).await;
        return Err(io::Error::new(io::ErrorKind::InvalidData, "нет шифрования"));
    }
    let mut first = [0; FIRST_LEN];
    r.read_exact(&mut first).await?;
    let (reply, sealer, opener) = accept(&hub.key, &first)?;
    w.write_all(&reply).await?;
    Ok((sealer, opener))
}

async fn read_frame(r: &mut impl Input, opener: &mut Opener) -> io::Result<ClientMsg> {
    let len = r.read_u16_le().await? as usize;
    if len > MAX_CLIENT_FRAME + OVERHEAD {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "слишком большой кадр"));
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).await?;
    decode(&opener.open(&buf)?)
}

async fn write_loop(
    mut w: impl AsyncWrite + Unpin,
    mut sealer: Sealer,
    mut rx: mpsc::Receiver<Arc<[u8]>>,
    kick: Arc<Notify>,
) {
    while let Some(b) = rx.recv().await {
        // Рассылка общая, а шифруется для каждого своим ключом.
        let Ok(b) = sealer.seal(&b[2..]) else { return kick.notify_one() };
        if !matches!(timeout(WRITE_TIMEOUT, w.write_all(&b)).await, Ok(Ok(()))) {
            kick.notify_one();
            return;
        }
    }
    let _ = w.shutdown().await;
}

pub async fn serve(hub: Arc<Hub>, mut stream: TcpStream, ip: IpAddr) {
    if !hub.ip_enter(ip) {
        return;
    }
    let _ = stream.set_nodelay(true);
    let mut start = [0; 2];
    if let Ok(Ok(_)) = timeout(HELLO_TIMEOUT, stream.read_exact(&mut start)).await {
        if start == *web::START {
            // Браузер: после моста разговор идёт так же, как с игрой.
            if let Some(mut pipe) = web::answer(stream).await {
                if let Ok(Ok(_)) = timeout(HELLO_TIMEOUT, pipe.read_exact(&mut start)).await {
                    let (r, w) = tokio::io::split(pipe);
                    talk(&hub, start, r, w, ip).await;
                }
            }
        } else {
            let (r, w) = stream.into_split();
            talk(&hub, start, r, w, ip).await;
        }
    }
    hub.ip_exit(ip);
}

async fn talk(
    hub: &Arc<Hub>,
    start: [u8; 2],
    mut reader: impl Input,
    mut w: impl AsyncWrite + Unpin + Send + 'static,
    ip: IpAddr,
) {
    let hello = timeout(HELLO_TIMEOUT, secure(hub, start, &mut reader, &mut w));
    let Ok(Ok((sealer, mut opener))) = hello.await else { return };
    let (tx, rx) = mpsc::channel(OUT_QUEUE);
    let kick = Arc::new(Notify::new());
    let mut writer = tokio::spawn(write_loop(w, sealer, rx, kick.clone()));

    let mut peer = Peer { id: hub.next_id(), name: String::new(), tx, kick };
    match timeout(HELLO_TIMEOUT, read_frame(&mut reader, &mut opener)).await {
        Ok(Ok(ClientMsg::Hello { version, name, token })) => match login(hub, ip, version, &name, token) {
            Ok((name, token)) => {
                peer.name = name;
                peer.send(&ServerMsg::Welcome {
                    id: peer.id,
                    name: peer.name.clone(),
                    server: hub.name.clone(),
                    token,
                });
                hub.session_open(&peer);
                println!("+ {} ({ip})", peer.name);
                let reason = Session::new(hub.clone(), peer.clone()).run(&mut reader, &mut opener).await;
                hub.session_close(&peer);
                println!("- {} ({reason})", peer.name);
            }
            Err(text) => peer.send(&ServerMsg::Fatal(text)),
        },
        _ => peer.send(&ServerMsg::Fatal("Клиент не представился".into())),
    }
    // Даём шанс дописать последнее сообщение.
    drop(peer);
    if timeout(Duration::from_secs(1), &mut writer).await.is_err() {
        writer.abort();
    }
}

fn login(
    hub: &Hub,
    ip: IpAddr,
    version: u16,
    name: &str,
    token: Option<String>,
) -> Result<(String, Option<String>), String> {
    if version != VERSION {
        return Err(format!("Версия протокола сервера — {VERSION}, клиента — {version}"));
    }
    if !valid_name(name) {
        return Err(format!("Имя: {MIN_NAME}–{MAX_NAME} букв, цифр, «_» или «-»"));
    }
    if !hub.store.exists(name) && !hub.may_register(ip) {
        return Err("Слишком много новых имён с вашего адреса".into());
    }
    hub.store.login(name, token.as_deref())
}

struct Session {
    hub: Arc<Hub>,
    peer: Peer,
    room: Option<mpsc::Sender<Cmd>>,
    class: Class,
    /// Желаемая команда.
    team: Team,
    chat: Limiter,
    react: Limiter,
    call: Limiter,
    create: Limiter,
    preview: Limiter,
    demo: Limiter,
}

impl Session {
    fn new(hub: Arc<Hub>, peer: Peer) -> Self {
        hub.move_to(&peer, None);
        Self {
            hub,
            peer,
            room: None,
            class: Class::default(),
            team: Team::default(),
            chat: Limiter::new(0.7, 5.0),
            react: Limiter::new(1.0, 3.0),
            call: Limiter::new(0.5, 3.0),
            create: Limiter::new(0.1, 3.0),
            preview: Limiter::new(4.0, 20.0),
            demo: Limiter::new(30.0, 60.0),
        }
    }

    async fn run(mut self, reader: &mut impl Input, opener: &mut Opener) -> String {
        let mut rate = Limiter::new(60.0, 120.0);
        let mut violations = 0;
        // Нарушителю место не держим, остальные могут вернуться после обрыва.
        let mut lost = true;
        let reason = loop {
            let msg = tokio::select! {
                _ = self.peer.kick.notified() => break "отключён сервером".to_string(),
                r = timeout(IDLE_TIMEOUT, read_frame(reader, opener)) => match r {
                    Err(_) => break "нет связи".into(),
                    Ok(Err(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break "вышел".into(),
                    Ok(Err(e)) => {
                        lost = e.kind() != io::ErrorKind::InvalidData;
                        break e.to_string();
                    }
                    Ok(Ok(m)) => m,
                },
            };
            if !rate.allow() {
                violations += 1;
                if violations > MAX_VIOLATIONS {
                    self.peer.send(&ServerMsg::Fatal("Слишком много запросов".into()));
                    lost = false;
                    break "флуд".into();
                }
                continue;
            }
            self.handle(msg).await;
        };
        if lost {
            self.to_room(Cmd::Lost(self.peer.id)).await;
        } else {
            self.leave_room().await;
        }
        reason
    }

    fn notice(&self, text: &str) {
        self.peer.send(&ServerMsg::Notice(text.into()));
    }

    async fn leave_room(&mut self) {
        if let Some(tx) = self.room.take() {
            let _ = tx.send(Cmd::Leave(self.peer.id)).await;
        }
    }

    async fn to_room(&self, cmd: Cmd) {
        if let Some(tx) = &self.room {
            let _ = tx.send(cmd).await;
        }
    }

    async fn join(&mut self, id: u32) {
        self.enter(id, false).await;
    }

    async fn watch(&mut self, id: u32) {
        self.enter(id, true).await;
    }

    async fn enter(&mut self, id: u32, watch: bool) {
        self.leave_room().await;
        self.hub.move_to(&self.peer, None);
        let Some(tx) = self.hub.room_tx(id) else {
            return self.notice("Комната уже закрыта");
        };
        let (reply, answer) = oneshot::channel();
        let peer = self.peer.clone();
        let cmd = if watch {
            Cmd::Watch { peer, reply }
        } else {
            Cmd::Join { peer, class: self.class, team: self.team, reply }
        };
        let _ = tx.send(cmd).await;
        match answer.await {
            Ok(Ok(())) => {
                self.hub.move_to(&self.peer, Some(id));
                self.room = Some(tx);
            }
            Ok(Err(text)) => self.notice(&text),
            Err(_) => self.notice("Комната уже закрыта"),
        }
    }

    async fn handle(&mut self, msg: ClientMsg) {
        let id = self.peer.id;
        match msg {
            ClientMsg::Hello { .. } => {}
            ClientMsg::Ping(n) => self.peer.send(&ServerMsg::Pong(n)),
            ClientMsg::ListRooms => {
                self.peer.send(&ServerMsg::Rooms(self.hub.room_list()));
                self.peer.send(&self.hub.online_list(&self.peer.name));
            }
            ClientMsg::ListMaps => {
                let maps = self.hub.maps.read().unwrap().iter().map(MapData::info).collect();
                self.peer.send(&ServerMsg::Maps(maps));
            }
            // Ответ в сотни раз больше запроса, поэтому лимит отдельный.
            ClientMsg::Preview(of) => {
                if self.preview.allow() {
                    if let Some(m) = self.hub.preview(of) {
                        self.peer.send(&m);
                    }
                }
            }
            ClientMsg::Leaderboard => {
                let (top, you) = self.hub.store.leaderboard(&self.peer.name);
                self.peer.send(&ServerMsg::Leaderboard { top, you });
            }
            ClientMsg::CreateRoom { name, mode, bots, map, rules } => {
                if !self.create.allow() {
                    return self.notice("Не так часто: подождите несколько секунд");
                }
                let mut name = clean_text(&name, MAX_ROOM_NAME);
                if name.is_empty() {
                    name = format!("Бой {}", self.peer.name);
                }
                let rules = rules.tidy();
                let rated = !matches!(map, MapChoice::Custom(_)) && rules.rated(mode);
                let room = self.hub.map_source(map, mode).and_then(|source| {
                    self.hub.create_room(Setup { name, mode, bots, source, permanent: false, rated, rules })
                });
                match room {
                    Ok(room) => self.join(room).await,
                    Err(e) => self.notice(&e),
                }
            }
            ClientMsg::JoinRoom(room) => self.join(room).await,
            ClientMsg::WatchRoom(room) => self.watch(room).await,
            ClientMsg::SetClass(class) => {
                self.class = class;
                self.to_room(Cmd::SetClass { id, class }).await;
            }
            ClientMsg::SetTeam(team) => self.team = team,
            ClientMsg::LeaveRoom => {
                self.leave_room().await;
                self.hub.move_to(&self.peer, None);
                self.peer.send(&ServerMsg::LeftRoom);
            }
            ClientMsg::Input { seq, dir, fire } => self.to_room(Cmd::Input { id, seq, dir, fire }).await,
            ClientMsg::Build => self.to_room(Cmd::Build(id)).await,
            ClientMsg::Chat { team_only, text } => {
                let text = clean_text(&text, MAX_CHAT);
                if text.is_empty() {
                    return;
                }
                if !self.chat.allow() {
                    return self.notice("Слишком много сообщений, подождите");
                }
                if self.room.is_some() {
                    self.to_room(Cmd::Chat { id, team_only, text }).await;
                } else {
                    self.hub.lobby_chat(&self.peer.name, text);
                }
            }
            ClientMsg::Call(call) => {
                if self.call.allow() {
                    self.to_room(Cmd::Call { id, call }).await;
                }
            }
            ClientMsg::Demo { id: demo, from } => {
                if self.demo.allow() {
                    self.to_room(Cmd::Demo { id, demo, from }).await;
                }
            }
            ClientMsg::React(reaction) => {
                if self.react.allow() {
                    self.to_room(Cmd::React { id, reaction }).await;
                }
            }
        }
    }
}
