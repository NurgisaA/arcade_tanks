//! Записи боёв: просмотр и скачивание с сервера.
//!
//! Просмотр — тот же экран, что в игре, только сообщения идут из файла.

use protocol::demo::Demo;
use protocol::{Report, ServerMsg, TICK_RATE};
use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// Папка скачанных записей.
pub fn folder() -> PathBuf {
    crate::profile::dir().unwrap_or_default().join("demos")
}

/// Самая свежая запись: из скачанных и из папки `demos` рядом.
pub fn latest() -> io::Result<PathBuf> {
    let folders = [folder(), "demos".into()];
    let files = folders.iter().filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten();
    files
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "demo"))
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "записей пока нет"))
}

/// Чаще сервер куски не отдаёт.
const PACE: Duration = Duration::from_millis(40);
const RETRY: Duration = Duration::from_secs(2);

/// Скачивание записи: просим по куску, следующий — после предыдущего.
pub struct Download {
    pub id: u32,
    size: usize,
    data: Vec<u8>,
    asked: Option<Instant>,
}

impl Download {
    pub fn new(id: u32, size: u32) -> Self {
        Self { id, size: size as usize, data: vec![], asked: None }
    }

    pub fn percent(&self) -> usize {
        self.data.len() * 100 / self.size.max(1)
    }

    /// С какого байта просить следующий кусок, если пора.
    pub fn ask(&mut self, now: Instant) -> Option<u32> {
        if self.asked.is_some_and(|t| now < t) {
            return None;
        }
        self.asked = Some(now + RETRY);
        Some(self.data.len() as u32)
    }

    /// Принимает кусок; `true` — запись получена целиком.
    pub fn part(&mut self, id: u32, from: u32, data: &[u8], now: Instant) -> bool {
        // Лишнее и повторное не нужно: размер объявлен заранее.
        if id == self.id && from as usize == self.data.len() && self.data.len() + data.len() <= self.size {
            self.data.extend_from_slice(data);
            self.asked = Some(now + PACE);
        }
        self.data.len() == self.size
    }

    /// Сохраняет запись и возвращает имя файла.
    pub fn save(&self, map: &str) -> io::Result<PathBuf> {
        Demo::from_bytes(&self.data)?; // битую не сохраняем
        let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let map: String = map.chars().filter(|c| c.is_alphanumeric()).collect();
        let path = folder().join(format!("{secs}-{map}.demo"));
        std::fs::create_dir_all(folder())?;
        std::fs::write(&path, &self.data)?;
        Ok(path)
    }
}

pub struct Player {
    demo: Demo,
    /// Сколько секунд записи уже показано.
    at: f64,
    next: usize,
    /// Чьими глазами смотрим: номер в списке участников.
    who: usize,
    me: u32,
    ready: VecDeque<ServerMsg>,
    last: Instant,
    pub speed: u8,
    pub paused: bool,
}

impl Player {
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
        Ok(Self::new(Demo::from_bytes(&std::fs::read(path)?)?))
    }

    pub fn new(demo: Demo) -> Self {
        let mut p = Self {
            demo,
            at: 0.0,
            next: 0,
            who: 0,
            me: 0,
            ready: VecDeque::new(),
            last: Instant::now(),
            speed: 1,
            paused: false,
        };
        p.rewind();
        p
    }

    /// Номер танка, за которым смотрим.
    pub fn me(&self) -> u32 {
        self.me
    }

    pub fn name(&self) -> String {
        self.demo.players.get(self.who).cloned().unwrap_or_default()
    }

    pub fn report(&self) -> &Report {
        &self.demo.report
    }

    pub fn joined(&self) -> ServerMsg {
        ServerMsg::Joined { room: 0, name: "Запись боя".into(), mode: self.demo.mode }
    }

    pub fn rewind(&mut self) {
        (self.at, self.next, self.last) = (0.0, 0, Instant::now());
        self.ready.clear();
        self.me = self.demo.frames.first().and_then(|f| f.view(self.who)).map_or(0, |v| v.0);
    }

    pub fn time(&self) -> f64 {
        self.at
    }

    fn second(&self, k: usize) -> f64 {
        let start = self.demo.frames.first().map_or(0, |f| f.tick);
        self.demo.frames.get(k).map_or(f64::MAX, |f| f.tick.saturating_sub(start) as f64 / TICK_RATE as f64)
    }

    pub fn length(&self) -> f64 {
        self.second(self.demo.frames.len().max(1) - 1)
    }

    /// Другой участник: на `by` мест дальше по списку. Возвращает последний
    /// кадр его глазами — без него на паузе ничего бы не изменилось.
    pub fn switch(&mut self, by: isize) -> Option<ServerMsg> {
        let n = self.demo.players.len().max(1) as isize;
        let past = &self.demo.frames[..self.next];
        for k in 1..=n {
            let who = (self.who as isize + by * k).rem_euclid(n) as usize;
            // Кто ещё не пришёл или уже вышел, того пропускаем.
            if let Some((id, snap)) = past.last().and_then(|f| f.view(who)) {
                (self.who, self.me) = (who, id);
                return Some(ServerMsg::Snapshot { ack: (0, 0), snap });
            }
        }
        None
    }

    /// Двигает время записи.
    pub fn advance(&mut self, now: Instant) {
        let dt = now.duration_since(self.last).as_secs_f64().min(0.1);
        self.last = now;
        if !self.paused {
            self.at = (self.at + dt * self.speed as f64).min(self.length() + 0.5);
        }
    }

    /// Следующее сообщение, если его время пришло.
    pub fn poll(&mut self) -> Option<ServerMsg> {
        while self.ready.is_empty() && self.second(self.next) <= self.at {
            let f = &self.demo.frames[self.next];
            self.next += 1;
            self.ready.extend(f.news.iter().cloned());
            if let Some((id, snap)) = f.view(self.who) {
                self.me = id;
                self.ready.push_back(ServerMsg::Snapshot { ack: (0, 0), snap });
            }
        }
        self.ready.pop_front()
    }

    pub fn ended(&self) -> bool {
        self.next >= self.demo.frames.len() && self.at >= self.length()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::demo::Writer;
    use protocol::Mode;

    fn demo(ticks: &[u32]) -> Vec<u8> {
        let mut w = Writer::default();
        ticks.iter().for_each(|t| w.frame(*t, vec![ServerMsg::Pong(*t)], vec![]));
        w.finish(Mode::Ffa, Report::default())
    }

    #[test]
    fn messages_come_at_their_time() {
        let mut p = Player::new(Demo::from_bytes(&demo(&[30, 31, 60])).unwrap());
        let step = |p: &mut Player| p.advance(p.last + Duration::from_millis(100));
        assert_eq!((p.poll(), p.poll()), (Some(ServerMsg::Pong(30)), None));
        step(&mut p);
        assert_eq!((p.poll(), p.poll()), (Some(ServerMsg::Pong(31)), None));
        p.paused = true;
        (0..20).for_each(|_| step(&mut p));
        assert!(p.poll().is_none() && p.switch(1).is_none(), "пауза");
        (p.paused, p.speed) = (false, 4);
        (0..3).for_each(|_| step(&mut p));
        assert_eq!((p.poll(), p.poll(), p.ended()), (Some(ServerMsg::Pong(60)), None, true));
        p.rewind();
        assert!(p.poll().is_some() && !p.ended());
    }

    #[test]
    fn download_survives_loss_and_nonsense() {
        let bytes: Vec<u8> = (0..100).collect();
        let (mut d, now) = (Download::new(7, 100), Instant::now());
        assert_eq!((d.ask(now), d.ask(now)), (Some(0), None), "по одному куску");
        assert_eq!(d.ask(now + RETRY), Some(0), "ответ потерялся — просим снова");
        assert!(!d.part(7, 0, &bytes[..60], now));
        assert!(!d.part(7, 0, &bytes[..60], now) && !d.part(8, 60, &bytes[60..], now));
        assert!(!d.part(7, 60, &[0; 90], now), "больше объявленного");
        assert_eq!((d.percent(), d.ask(now + PACE)), (60, Some(60)));
        assert!(d.part(7, 60, &bytes[60..], now) && d.data == bytes);
        assert!(d.save("x").is_err(), "это не запись боя");
    }
}
