//! Клавиатура. Умеет работать в двух режимах:
//!
//! * терминал сообщает об отпускании клавиш (kitty, foot, WezTerm, Ghostty…) —
//!   танк едет, пока клавиша зажата;
//! * обычный терминал — танк едет после нажатия до команды «стоп» (X), потому
//!   что узнать об отпускании клавиши там невозможно.

use protocol::Dir;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use std::time::{Duration, Instant};

/// Приводит букву к латинской по положению клавиши: ЙЦУКЕН → QWERTY.
pub fn latin(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбю";
    const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
    RU.chars().position(|r| r == c).and_then(|i| EN.chars().nth(i)).unwrap_or(c)
}

/// Цифра на клавише. В казахской раскладке на их месте буквы.
pub fn digit(c: char) -> Option<usize> {
    const KZ: &str = "\"әіңғ,";
    let c = c.to_lowercase().next().unwrap_or(c);
    KZ.chars().position(|k| k == c).map(|i| i + 1).or(c.to_digit(10).map(|d| d as usize))
}

fn direction(code: KeyCode) -> Option<Dir> {
    match code {
        KeyCode::Up => Some(Dir::Up),
        KeyCode::Down => Some(Dir::Down),
        KeyCode::Left => Some(Dir::Left),
        KeyCode::Right => Some(Dir::Right),
        KeyCode::Char(c) => match latin(c) {
            'w' => Some(Dir::Up),
            's' => Some(Dir::Down),
            'a' => Some(Dir::Left),
            'd' => Some(Dir::Right),
            _ => None,
        },
        _ => None,
    }
}

pub struct Controls {
    pub releases: bool,
    held: Vec<Dir>,
    fire_held: bool,
    fire_until: Option<Instant>,
}

impl Controls {
    pub fn new(releases: bool) -> Self {
        Self { releases, held: vec![], fire_held: false, fire_until: None }
    }

    pub fn stop(&mut self) {
        self.held.clear();
        self.fire_held = false;
        self.fire_until = None;
    }

    /// Возвращает true, если клавиша относится к управлению танком.
    pub fn key(&mut self, k: KeyEvent) -> bool {
        let release = k.kind == KeyEventKind::Release;
        if let Some(d) = direction(k.code) {
            if !(k.kind == KeyEventKind::Repeat && self.held.contains(&d)) {
                self.held.retain(|h| *h != d && self.releases);
                if !release {
                    self.held.push(d);
                }
            }
            return true;
        }
        match k.code {
            KeyCode::Char(' ') => {
                if self.releases {
                    self.fire_held = !release;
                } else {
                    self.fire_until = Some(Instant::now() + Duration::from_millis(150));
                }
                true
            }
            KeyCode::Char(c) if latin(c) == 'x' => {
                self.held.clear();
                true
            }
            _ => false,
        }
    }

    pub fn state(&self) -> (Option<Dir>, bool) {
        let fire = self.fire_held || self.fire_until.is_some_and(|t| Instant::now() < t);
        (self.held.last().copied(), fire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn key(c: char, kind: KeyEventKind) -> KeyEvent {
        KeyEvent::new_with_kind(KeyCode::Char(c), KeyModifiers::NONE, kind)
    }

    #[test]
    fn digits_work_in_every_layout() {
        for (n, keys) in [(1, "1\""), (2, "2ә"), (3, "3іІ"), (6, "6,")] {
            assert!(keys.chars().all(|c| digit(c) == Some(n)), "{keys}");
        }
        assert_eq!((digit('g'), digit('п')), (None, None));
    }

    #[test]
    fn cyrillic_layout() {
        assert_eq!("цфывтеч".chars().map(latin).collect::<String>(), "wasdntx");
    }

    #[test]
    fn last_held_key_wins() {
        let mut c = Controls::new(true);
        c.key(key('w', KeyEventKind::Press));
        c.key(key('в', KeyEventKind::Press));
        assert_eq!(c.state().0, Some(Dir::Right));
        c.key(key('в', KeyEventKind::Release));
        assert_eq!(c.state().0, Some(Dir::Up));
        c.key(key('w', KeyEventKind::Release));
        assert_eq!(c.state(), (None, false));
    }

    #[test]
    fn cruise_without_releases() {
        let mut c = Controls::new(false);
        c.key(key('w', KeyEventKind::Press));
        c.key(key('a', KeyEventKind::Press));
        c.key(key(' ', KeyEventKind::Press));
        assert_eq!(c.state(), (Some(Dir::Left), true));
        c.key(key('x', KeyEventKind::Press));
        assert_eq!(c.state().0, None);
    }
}
