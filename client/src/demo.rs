//! Просмотр записи боя: тот же экран, что в игре, только сообщения идут не с
//! сервера, а из файла.

use protocol::{Demo, ServerMsg, TICK_RATE};
use std::time::Instant;

pub struct Player {
    demo: Demo,
    /// Сколько секунд записи уже показано.
    at: f64,
    next: usize,
    last: Instant,
    pub speed: u8,
    pub paused: bool,
}

impl Player {
    pub fn open(path: &str) -> std::io::Result<Self> {
        Ok(Self::new(Demo::from_bytes(&std::fs::read(path)?)?))
    }

    pub fn new(demo: Demo) -> Self {
        Self { demo, at: 0.0, next: 0, last: Instant::now(), speed: 1, paused: false }
    }

    pub fn me(&self) -> u32 {
        self.demo.me
    }

    /// Имя того, чьими глазами снято: с него начинается заголовок.
    pub fn name(&self) -> String {
        self.demo.title.split(" — ").next().unwrap_or_default().into()
    }

    pub fn joined(&self) -> ServerMsg {
        ServerMsg::Joined { room: 0, name: "Запись боя".into(), mode: self.demo.mode }
    }

    pub fn rewind(&mut self) {
        (self.at, self.next, self.last) = (0.0, 0, Instant::now());
    }

    pub fn time(&self) -> f64 {
        self.at
    }

    fn second(&self, k: usize) -> f64 {
        let start = self.demo.frames.first().map_or(0, |f| f.0);
        self.demo.frames.get(k).map_or(f64::MAX, |f| f.0.saturating_sub(start) as f64 / TICK_RATE as f64)
    }

    pub fn length(&self) -> f64 {
        self.second(self.demo.frames.len().max(1) - 1)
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
        if self.second(self.next) > self.at {
            return None;
        }
        self.next += 1;
        self.demo.frames.get(self.next - 1).map(|f| f.1.clone())
    }

    pub fn ended(&self) -> bool {
        self.next >= self.demo.frames.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{Mode, VERSION};
    use std::time::Duration;

    #[test]
    fn messages_come_at_their_time() {
        let frames = vec![(30, ServerMsg::Pong(1)), (31, ServerMsg::Pong(2)), (60, ServerMsg::Pong(3))];
        let demo = Demo { version: VERSION, title: "x".into(), mode: Mode::Ffa, me: 1, frames };
        assert_eq!(Demo::from_bytes(&demo.to_bytes().unwrap()).unwrap(), demo);
        let mut old = demo.clone();
        old.version = VERSION - 1;
        assert!(Demo::from_bytes(&old.to_bytes().unwrap()).is_err(), "запись старой версии");
        let mut p = Player::new(demo);
        let step = |p: &mut Player| p.advance(p.last + Duration::from_millis(100));
        assert_eq!((p.poll(), p.poll()), (Some(ServerMsg::Pong(1)), None));
        step(&mut p);
        assert_eq!((p.poll(), p.poll()), (Some(ServerMsg::Pong(2)), None));
        p.paused = true;
        (0..20).for_each(|_| step(&mut p));
        assert_eq!(p.poll(), None, "пауза");
        (p.paused, p.speed) = (false, 4);
        (0..3).for_each(|_| step(&mut p));
        assert_eq!((p.poll(), p.poll(), p.ended()), (Some(ServerMsg::Pong(3)), None, true));
        p.rewind();
        assert!(p.poll().is_some() && !p.ended());
    }
}
