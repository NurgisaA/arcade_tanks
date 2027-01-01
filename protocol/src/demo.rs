//! Запись боя: всё, что сервер показал бы каждому участнику, и итоги.
//!
//! Участники видят почти одно и то же, поэтому каждый предмет хранится один
//! раз с пометкой, кому он виден. Файл — версия (u16 LE) и сжатый поток
//! записей: пишется он по ходу боя и целиком в памяти не разворачивается.

use crate::*;
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use std::io::{Read, Write};

/// Больше не разворачиваем: файл мог прийти откуда угодно.
const MAX_SIZE: u64 = 96 * 1024 * 1024;
/// Столько участников различает пометка видимости.
pub const MAX_VIEWERS: usize = 32;

/// Кому видно: бит на участника.
type Seen<T> = Vec<(T, u32)>;

/// Один такт глазами сразу всех.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Shot {
    common: Snapshot,
    /// Место в списке участников, номер танка и его панель.
    viewers: Vec<(u8, u32, You)>,
    tanks: Seen<TankView>,
    bullets: Seen<BulletView>,
    pickups: Seen<PickupView>,
    fx: Seen<Fx>,
}

fn note<T: PartialEq>(list: &mut Seen<T>, items: Vec<T>, bit: u32) {
    // Одинаковых предметов бывает и два: каждый отмечаем по разу.
    for item in items {
        match list.iter_mut().find(|x| x.0 == item && x.1 & bit == 0) {
            Some(x) => x.1 |= bit,
            None => list.push((item, bit)),
        }
    }
}

impl Shot {
    fn new(views: Vec<(u8, u32, Snapshot)>) -> Option<Self> {
        let mut common = views.first()?.2.clone();
        (common.tanks, common.bullets, common.pickups, common.fx) = (vec![], vec![], vec![], vec![]);
        let mut s =
            Self { common, viewers: vec![], tanks: vec![], bullets: vec![], pickups: vec![], fx: vec![] };
        for (k, id, v) in views {
            let bit = 1 << k;
            note(&mut s.tanks, v.tanks, bit);
            note(&mut s.bullets, v.bullets, bit);
            note(&mut s.pickups, v.pickups, bit);
            note(&mut s.fx, v.fx, bit);
            s.viewers.push((k, id, v.you));
        }
        Some(s)
    }

    fn view(&self, who: usize) -> Option<(u32, Snapshot)> {
        fn mine<T: Clone>(list: &Seen<T>, who: usize) -> Vec<T> {
            list.iter().filter(|x| x.1 >> who & 1 == 1).map(|x| x.0.clone()).collect()
        }
        let (_, id, you) = self.viewers.iter().find(|v| v.0 as usize == who)?;
        let snap = Snapshot {
            you: you.clone(),
            tanks: mine(&self.tanks, who),
            bullets: mine(&self.bullets, who),
            pickups: mine(&self.pickups, who),
            fx: mine(&self.fx, who),
            ..self.common.clone()
        };
        Some((*id, snap))
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Frame {
    pub tick: u32,
    /// Общие для всех сообщения: карта, её изменения, состав, лента.
    pub news: Vec<ServerMsg>,
    shot: Option<Shot>,
}

impl Frame {
    /// Номер танка и кадр глазами участника `who`.
    pub fn view(&self, who: usize) -> Option<(u32, Snapshot)> {
        self.shot.as_ref()?.view(who)
    }
}

#[derive(Serialize, Deserialize)]
enum Record {
    Frame(Box<Frame>),
    End { mode: Mode, players: Vec<String>, report: Report },
}

/// Пишет бой такт за тактом.
pub struct Writer {
    out: ZlibEncoder<Vec<u8>>,
    /// Имена участников: место в списке — бит видимости.
    players: Vec<String>,
}

impl Default for Writer {
    fn default() -> Self {
        let out = VERSION.to_le_bytes().to_vec();
        Self { out: ZlibEncoder::new(out, Compression::new(6)), players: vec![] }
    }
}

impl Writer {
    fn put(&mut self, r: &Record) {
        let bytes = postcard::to_stdvec(r).unwrap_or_default();
        // Запись в память ошибкой не кончается.
        let _ = self.out.write_all(&bytes);
    }

    /// `views` — имя, номер танка и кадр каждого участника.
    pub fn frame(&mut self, tick: u32, news: Vec<ServerMsg>, views: Vec<(String, u32, Snapshot)>) {
        let mut list = vec![];
        for (name, id, snap) in views {
            // Вернувшийся после обрыва занимает своё прежнее место.
            let k = self.players.iter().position(|p| *p == name).unwrap_or(self.players.len());
            if k == self.players.len() {
                self.players.push(name);
            }
            if k < MAX_VIEWERS {
                list.push((k as u8, id, snap));
            }
        }
        self.put(&Record::Frame(Box::new(Frame { tick, news, shot: Shot::new(list) })));
    }

    /// Сколько места уже занято.
    pub fn size(&self) -> usize {
        self.out.get_ref().len()
    }

    pub fn finish(mut self, mode: Mode, report: Report) -> Vec<u8> {
        let players = std::mem::take(&mut self.players);
        self.put(&Record::End { mode, players, report });
        self.out.finish().unwrap_or_default()
    }
}

/// Прочитанная запись.
#[derive(Clone, Debug)]
pub struct Demo {
    pub mode: Mode,
    pub players: Vec<String>,
    pub frames: Vec<Frame>,
    pub report: Report,
}

impl Demo {
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let (version, body) = bytes.split_first_chunk().ok_or_else(|| bad_data("это не запись боя"))?;
        let version = u16::from_le_bytes(*version);
        if version != VERSION {
            return Err(bad_data(format!("запись версии {version}, а игра — {VERSION}")));
        }
        let mut data = vec![];
        ZlibDecoder::new(body).take(MAX_SIZE).read_to_end(&mut data)?;
        let (mut rest, mut frames) = (&data[..], vec![]);
        loop {
            let (r, next) = postcard::take_from_bytes(rest).map_err(bad_data)?;
            rest = next;
            match r {
                Record::Frame(f) => frames.push(*f),
                Record::End { mode, players, report } => return Ok(Self { mode, players, frames, report }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(tick: u32, hp: u8, tanks: &[i16]) -> Snapshot {
        let you = You {
            team: Team::Solo,
            alive: true,
            hp,
            shield: false,
            class: Class::Medium,
            next_class: Class::Medium,
            effects: vec![],
            respawn_s: None,
            acc: 0,
            blocks: 2,
            refill_s: None,
            gun: GunView::default(),
            site: None,
            cam_x: 0,
            cam_y: 0,
            cam_dir: Dir::Up,
            cam_up: false,
            view: 70,
            shared: false,
            slow_turn: false,
        };
        let boom = |x: &i16| Fx { kind: FxKind::Hit, x: *x, y: 1 };
        Snapshot {
            tick,
            phase: Phase::Playing,
            paused: 0,
            time_left: 9,
            score: [1, 2],
            alive: 2,
            you,
            tanks: vec![],
            bullets: vec![],
            pickups: vec![],
            flags: vec![],
            points: vec![],
            zone: None,
            fx: tanks.iter().map(boom).collect(),
        }
    }

    #[test]
    fn everyone_gets_back_exactly_what_they_saw() {
        let (a, b) = (snap(5, 4, &[1, 1, 2]), snap(5, 2, &[1, 3]));
        let mut w = Writer::default();
        w.frame(5, vec![ServerMsg::Pong(1)], vec![("А".into(), 10, a.clone()), ("Б".into(), 20, b.clone())]);
        // «Б» вернулся под новым номером, пришёл «В».
        w.frame(6, vec![], vec![("В".into(), 30, a.clone()), ("Б".into(), 21, b.clone())]);
        let bytes = w.finish(Mode::Ctf, Report::default());
        let d = Demo::from_bytes(&bytes).unwrap();
        assert_eq!((d.mode, d.players), (Mode::Ctf, vec!["А".to_string(), "Б".into(), "В".into()]));
        assert_eq!(
            (d.frames[0].view(0), d.frames[0].view(1)),
            (Some((10, a.clone())), Some((20, b.clone())))
        );
        assert_eq!((d.frames[0].view(2), d.frames[1].view(0)), (None, None));
        assert_eq!((d.frames[1].view(1), d.frames[1].view(2)), (Some((21, b)), Some((30, a))));
        assert_eq!(d.frames[0].news, vec![ServerMsg::Pong(1)]);
        // Испорченный и чужой файлы — ошибка, а не паника.
        assert!(Demo::from_bytes(&bytes[..bytes.len() / 2]).is_err());
        assert!(Demo::from_bytes(&[0, 0, 1, 2]).is_err() && Demo::from_bytes(&[1]).is_err());
    }
}
