//! Просмотр записи боя: тот же экран, что в игре, только сообщения идут не с
//! сервера, а из файла.

use protocol::{Demo, ServerMsg, TICK_RATE};
use std::time::Instant;

pub struct Player {
    demo: Demo,
    /// Сколько секунд записи уже показано.
    at: f64,
    next: usize,
    /// Чьими глазами смотрим: номер в списке участников.
    who: usize,
    last: Instant,
    pub speed: u8,
    pub paused: bool,
}

impl Player {
    pub fn open(path: &str) -> std::io::Result<Self> {
        Ok(Self::new(Demo::from_bytes(&std::fs::read(path)?)?))
    }

    pub fn new(demo: Demo) -> Self {
        Self { demo, at: 0.0, next: 0, who: 0, last: Instant::now(), speed: 1, paused: false }
    }

    pub fn me(&self) -> u32 {
        self.demo.players.get(self.who).map_or(0, |p| p.0)
    }

    /// Имя того, чьими глазами смотрим.
    pub fn name(&self) -> String {
        self.demo.players.get(self.who).map_or(String::new(), |p| p.1.clone())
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

    /// Другой участник: на `by` мест дальше по списку. Возвращает последний
    /// кадр его глазами — без него на паузе ничего бы не изменилось.
    pub fn switch(&mut self, by: isize) -> Option<ServerMsg> {
        self.who = (self.who as isize + by).rem_euclid(self.demo.players.len().max(1) as isize) as usize;
        let me = self.me();
        let past = &self.demo.frames[..self.next.min(self.demo.frames.len())];
        past.iter().rev().find(|f| f.1 == me).map(|f| f.2.clone())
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
        while self.second(self.next) <= self.at {
            self.next += 1;
            let (_, to, msg) = &self.demo.frames[self.next - 1];
            if *to == 0 || *to == self.me() {
                return Some(msg.clone());
            }
        }
        None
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
        let frames = vec![
            (30, 0, ServerMsg::Pong(1)),
            (31, 7, ServerMsg::Pong(2)),
            (31, 8, ServerMsg::Pong(20)),
            (60, 0, ServerMsg::Pong(3)),
        ];
        let demo = Demo {
            version: VERSION,
            title: "x".into(),
            mode: Mode::Ffa,
            players: vec![(7, "А".into()), (8, "Б".into())],
            frames,
        };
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
        assert_eq!((p.switch(1), p.me(), p.name()), (Some(ServerMsg::Pong(20)), 8, "Б".into()));
        assert_eq!((p.switch(1), p.me()), (Some(ServerMsg::Pong(2)), 7), "по кругу");
        (0..20).for_each(|_| step(&mut p));
        assert_eq!(p.poll(), None, "пауза");
        (p.paused, p.speed) = (false, 4);
        (0..3).for_each(|_| step(&mut p));
        assert_eq!((p.poll(), p.poll(), p.ended()), (Some(ServerMsg::Pong(3)), None, true));
        p.rewind();
        assert!(p.poll().is_some() && !p.ended());
    }
}
