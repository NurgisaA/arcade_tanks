//! Ядро страницы для браузера: шифрование, протокол, сглаживание движения,
//! туман и фактуры клеток. Рисует и читает клавиши JavaScript (`page/`).
//!
//! Данные ходят через память модуля: JS кладёт байты в буфер [`reserve`],
//! ответы приходят вызовом `event` с текстом JSON.

#[cfg(target_arch = "wasm32")]
mod abi;

use protocol::crypto::{Greeting, Opener, Sealer};
use protocol::sight::Eye;
use protocol::*;
use serde_json::{json, Value};
use std::io;
use view::fog::{team_eyes, Fog};
use view::smooth::Smooth;
use view::tiles;

/// Связь с внешним миром.
pub trait Host {
    fn send(&mut self, bytes: &[u8]);
    fn event(&mut self, text: &str);
}

enum Link {
    Off,
    Greeting(Box<Greeting>),
    On(Box<(Sealer, Opener)>),
}

pub struct Core<H> {
    host: H,
    link: Link,
    /// Ещё не разобранные байты: кадр мог прийти по частям.
    inbox: Vec<u8>,
    me: u32,
    map: Option<MapData>,
    smooth: Smooth,
    fog: Fog,
    /// Освещённость клеток, 0–255: отсюда её читает JS.
    light: Vec<u8>,
    pixels: Vec<u8>,
    seq: u32,
    sent: (Option<Dir>, bool),
    last: f64,
}

/// Сколько обычно нужно для победы; `None` — зависит от карты или не бывает.
fn usual_goal(mode: Mode) -> Option<u16> {
    match mode {
        Mode::Ffa => Some(FFA_FRAGS),
        Mode::Teams => Some(TEAM_FRAGS),
        Mode::Ctf => Some(CTF_CAPTURES),
        Mode::Control | Mode::Royale => None,
    }
}

/// Подписи и числа, чтобы не повторять их в JS.
fn about() -> Value {
    let class = |c: Class| {
        let s = c.stats();
        json!({"id": c, "title": c.title(), "about": c.about(), "hp": s.hp, "burst": s.burst, "range": s.range,
            "speed": s.speed, "reload": s.refill as f32 / TICK_RATE as f32, "damage": s.damage, "view": s.view})
    };
    json!({
        "version": VERSION,
        "tile": TILE, "unit": UNIT,
        "point_radius": POINT_RADIUS,
        "max_name": MAX_NAME, "max_chat": MAX_CHAT, "max_room": MAX_ROOM_NAME, "max_fill": MAX_FILL, "max_seats": MAX_SEATS,
        "loot": Loot::ALL.map(|l| json!({"id": l, "title": l.title()})),
        "modes": Mode::ALL.map(|m| json!({"id": m, "title": m.title(), "teams": m.has_teams(), "rules": Rules::usual(m),
            "goal": usual_goal(m)})),
        "classes": Class::ALL.map(class),
        "pickups": PickupKind::ALL.map(|p| json!({"id": p, "title": p.title()})),
        "skills": Skill::ALL.map(|s| json!({"id": s, "title": s.title()})),
        "sizes": Size::ALL.map(|s| json!({"id": s, "title": s.title()})),
        "calls": TeamCall::ALL.map(|c| json!({"id": c, "title": c.title()})),
        "reactions": Reaction::ALL.map(|r| json!({"id": r, "emoji": r.emoji()})),
    })
}

impl<H: Host> Core<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            link: Link::Off,
            inbox: vec![],
            me: 0,
            map: None,
            smooth: Smooth::new(0, 0.0),
            fog: Fog::default(),
            light: vec![],
            pixels: vec![],
            seq: 0,
            sent: (None, false),
            last: 0.0,
        }
    }

    fn tell(&mut self, kind: &str, body: Value) {
        self.host.event(&json!({ kind: body }).to_string());
    }

    pub fn about(&mut self) {
        self.tell("About", about());
    }

    /// Соединение открылось: начинаем рукопожатие.
    pub fn open(&mut self) -> io::Result<()> {
        let (greeting, first) = Greeting::new()?;
        self.link = Link::Greeting(Box::new(greeting));
        self.inbox.clear();
        self.me = 0;
        self.host.send(&first);
        Ok(())
    }

    /// Пришли байты от сервера.
    pub fn receive(&mut self, bytes: &[u8], now: f64) -> io::Result<()> {
        self.inbox.extend_from_slice(bytes);
        while let Some(body) = self.take_frame() {
            match std::mem::replace(&mut self.link, Link::Off) {
                Link::Off => return Ok(()),
                Link::Greeting(g) => {
                    let (sealer, opener, key) = g.finish(&body)?;
                    self.link = Link::On(Box::new((sealer, opener)));
                    self.tell("Secure", json!(crypto::key_code(&key)));
                }
                Link::On(mut keys) => {
                    let msg = decode(&keys.1.open(&body)?)?;
                    self.link = Link::On(keys);
                    self.on_msg(msg, now);
                }
            }
        }
        Ok(())
    }

    fn take_frame(&mut self) -> Option<Vec<u8>> {
        let (len, rest) = self.inbox.split_first_chunk::<2>()?;
        let len = u16::from_le_bytes(*len) as usize;
        let body = rest.get(..len)?.to_vec();
        self.inbox.drain(..2 + len);
        Some(body)
    }

    fn send(&mut self, msg: &ClientMsg) -> io::Result<()> {
        if let Link::On(keys) = &mut self.link {
            let frame = keys.0.seal(&encode(msg)?[2..])?;
            self.host.send(&frame);
        }
        Ok(())
    }

    /// Команда со страницы: [`ClientMsg`] в JSON. Версию протокола ставим сами.
    pub fn command(&mut self, text: &[u8]) -> io::Result<()> {
        let mut msg: ClientMsg = serde_json::from_slice(text)?;
        if let ClientMsg::Hello { version, .. } = &mut msg {
            *version = VERSION;
        }
        self.send(&msg)
    }

    /// Карта из файла игрока: событие `File` с картой или с причиной отказа.
    pub fn file(&mut self, text: &[u8]) {
        let map = MapData::parse(&String::from_utf8_lossy(text), "Своя карта");
        self.tell("File", json!(map));
    }

    /// Чего хочет игрок. Серверу уходит только то, что изменилось.
    pub fn input(&mut self, dir: Option<Dir>, fire: bool, now: f64) -> io::Result<()> {
        if self.sent == (dir, fire) {
            return Ok(());
        }
        self.sent = (dir, fire);
        self.seq = self.seq.wrapping_add(1);
        if let Some(map) = &self.map {
            self.smooth.input(now, map, self.seq, dir);
        }
        self.send(&ClientMsg::Input { seq: self.seq, dir, fire })
    }

    fn on_msg(&mut self, msg: ServerMsg, now: f64) {
        match msg {
            ServerMsg::Snapshot { ack, snap } => {
                if let Some(map) = &self.map {
                    self.smooth.snapshot(now, map, ack, snap);
                }
                return;
            }
            ServerMsg::Map(ref m) => {
                if m.tiles.is_empty() || m.w as usize * m.h as usize != m.tiles.len() {
                    return;
                }
                self.fog = Fog::default();
                self.map = Some(m.clone());
            }
            ServerMsg::Tiles(ref list) => {
                self.fog.stale();
                for (i, t) in list {
                    if let Some(x) = self.map.as_mut().and_then(|m| m.tiles.get_mut(*i as usize)) {
                        *x = *t;
                    }
                }
            }
            ServerMsg::Welcome { id, .. } => self.me = id,
            ServerMsg::Joined { .. } => {
                self.map = None;
                self.smooth = Smooth::new(self.me, now);
                (self.seq, self.sent) = (0, (None, false));
            }
            _ => {}
        }
        if let Ok(text) = serde_json::to_string(&msg) {
            self.host.event(&text);
        }
    }

    /// Кадр на момент `now`: приходит событием `Frame`, свет — в [`Self::light`].
    pub fn frame(&mut self, now: f64) -> bool {
        let Some(map) = &self.map else { return false };
        let Some((f, fx)) = self.smooth.frame(now, map) else { return false };
        let you = &f.snap.you;
        let near = |t: &&TankView| (t.x + 2 - you.cam_x).abs() <= 1 && (t.y + 2 - you.cam_y).abs() <= 1;
        let tank = f.snap.tanks.iter().find(near);
        let eye = Eye {
            at: (you.cam_x as i32, you.cam_y as i32),
            up: tank.map_or(you.cam_up, |t| t.up),
            dir: tank.map_or(you.cam_dir, |t| t.dir),
            range: you.view as i32,
        };
        let (eyes, posts) = team_eyes(map, &f.snap, eye);
        self.fog.update(map, &eyes, &posts, (now - self.last).clamp(0.0, 0.1) as f32);
        self.last = now;
        self.light.clear();
        for y in 0..map.h as i32 {
            self.light.extend((0..map.w as i32).map(|x| (self.fog.light(x, y) * 255.0) as u8));
        }
        let body = json!({"snap": f.snap, "tanks": f.tanks, "cam": f.cam, "dir": eye.dir, "fx": fx});
        self.tell("Frame", body);
        true
    }

    pub fn light(&self) -> &[u8] {
        &self.light
    }

    /// Рисунок клетки `side`×`side` в RGBA.
    pub fn tile(&mut self, at: (i32, i32), side: i32, time: f32) -> &[u8] {
        self.pixels.clear();
        if let Some(map) = self.map.as_ref().filter(|_| (1..=64).contains(&side)) {
            let k = |i: i32| (i as f32 + 0.5) / side as f32;
            for i in 0..side * side {
                let [r, g, b] = tiles::rgb(tiles::tile(map, at, (k(i % side), k(i / side)), side, time));
                self.pixels.extend([r, g, b, 255]);
            }
        }
        &self.pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::crypto::{accept, ServerKey};

    #[derive(Default)]
    struct Log {
        sent: Vec<Vec<u8>>,
        events: Vec<Value>,
    }
    impl Host for Log {
        fn send(&mut self, bytes: &[u8]) {
            self.sent.push(bytes.to_vec());
        }
        fn event(&mut self, text: &str) {
            self.events.push(serde_json::from_str(text).unwrap());
        }
    }

    #[test]
    fn talks_to_a_server_even_in_small_pieces() {
        let key = ServerKey::generate().unwrap();
        let mut core = Core::new(Log::default());
        core.open().unwrap();
        let (reply, mut sealer, mut opener) = accept(&key, &core.host.sent[0][2..]).unwrap();
        let hello = ServerMsg::Welcome { id: 7, name: "Ann".into(), server: "s".into(), token: None };
        let frame = sealer.seal(&encode(&hello).unwrap()[2..]).unwrap();
        for b in reply.iter().chain(&frame) {
            core.receive(&[*b], 0.0).unwrap();
        }
        assert_eq!(core.host.events[0]["Secure"], crypto::key_code(&key.public));
        assert_eq!((core.host.events[1]["Welcome"]["id"].as_u64(), core.me), (Some(7), 7));

        core.command(br#"{"Hello":{"version":0,"name":"Ann","token":null}}"#).unwrap();
        core.command(br#"{"SetClass":"Sniper"}"#).unwrap();
        let mut read =
            |i: usize| decode::<ClientMsg>(&opener.open(&core.host.sent[i][2..]).unwrap()).unwrap();
        assert!(matches!(read(1), ClientMsg::Hello { version: VERSION, .. }));
        assert!(matches!(read(2), ClientMsg::SetClass(Class::Sniper)));
        assert!(core.command(b"{}").is_err());
    }

    #[test]
    fn input_is_sent_only_when_it_changes() {
        let key = ServerKey::generate().unwrap();
        let mut core = Core::new(Log::default());
        core.open().unwrap();
        let (reply, ..) = accept(&key, &core.host.sent[0][2..]).unwrap();
        core.receive(&reply, 0.0).unwrap();
        for dir in [Some(Dir::Up), Some(Dir::Up), None, None] {
            core.input(dir, false, 0.0).unwrap();
        }
        assert_eq!(core.host.sent.len(), 1 + 2);
        assert!(!core.frame(0.0), "без карты рисовать нечего");
    }
}
