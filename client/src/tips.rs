//! Подсказки в бою. Каждая появляется, когда она к месту, и только один раз;
//! если игрок сам нажал нужную клавишу, подсказка о ней уже не нужна.

use crate::app::Match;
use crate::controls::latin;
use crate::profile::Profile;
use protocol::motion::Ground;
use protocol::{MapData, Mode, Phase, Snapshot, Tile, TILE};
use ratatui::crossterm::event::KeyCode;
use std::time::{Duration, Instant};

const SHOW: Duration = Duration::from_secs(8);
/// Показанная меньше этого не считается прочитанной.
const READ: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_secs(4);

/// Что подсказке нужно знать о бое.
struct Scene<'a> {
    mode: Mode,
    s: &'a Snapshot,
    me: u32,
    map: Option<&'a MapData>,
}

impl Scene<'_> {
    fn alive(&self) -> bool {
        self.s.you.alive
    }
    /// Есть ли поблизости такая клетка.
    fn near(&self, tile: Tile) -> bool {
        let (x, y) = (self.s.you.cam_x as i32 / TILE, self.s.you.cam_y as i32 / TILE);
        let around = || (-7..=7).flat_map(|dy| (-7..=7).map(move |dx| (dx, dy)));
        self.alive() && self.map.is_some_and(|m| around().any(|(dx, dy)| m.tile(x + dx, y + dy) == tile))
    }
    fn carrying(&self) -> bool {
        self.s.flags.iter().any(|f| f.carrier == Some(self.me))
    }
    fn own_flag_home(&self) -> bool {
        self.s.flags.iter().all(|f| f.team != self.s.you.team || f.home)
    }
}

struct Tip {
    id: &'static str,
    /// Клавиши, которые учат тому же.
    keys: &'static str,
    text: &'static str,
    when: fn(&Scene) -> bool,
}

/// По важности: сначала то, что нужно прямо сейчас.
const TIPS: &[Tip] = &[
    Tip {
        id: "flag-stolen",
        keys: "",
        text: "Ваш флаг не на базе: захват засчитают, когда его вернут",
        when: |c| c.carrying() && !c.own_flag_home(),
    },
    Tip {
        id: "flag", keys: "", text: "Флаг у вас! Везите его на свою базу", when: |c| c.carrying()
    },
    Tip {
        id: "class",
        keys: "q",
        text: "Q — сменить класс: появитесь уже на новом танке",
        when: |c| !c.alive() && c.s.you.respawn_s.is_some(),
    },
    Tip { id: "drive", keys: "wasd", text: "WASD или стрелки — ехать", when: |c| c.alive() },
    Tip { id: "fire", keys: " ", text: "Пробел — огонь", when: |c| c.alive() },
    Tip {
        id: "goal-ffa",
        keys: "",
        text: "Здесь каждый сам за себя: побеждает тот, кто подбил больше",
        when: |c| c.mode == Mode::Ffa,
    },
    Tip {
        id: "goal-teams",
        keys: "",
        text: "Побеждает команда, которая подбила больше. По своим огонь отключён",
        when: |c| c.mode == Mode::Teams,
    },
    Tip {
        id: "goal-ctf",
        keys: "",
        text: "Заберите флаг с чужой базы и привезите на свою",
        when: |c| c.mode == Mode::Ctf,
    },
    Tip {
        id: "goal-control",
        keys: "",
        text: "Встаньте в круг точки и не пускайте врагов: она станет вашей",
        when: |c| c.mode == Mode::Control,
    },
    Tip {
        id: "goal-royale",
        keys: "",
        text: "Жизнь одна, а безопасная зона сужается: держитесь внутри",
        when: |c| c.mode == Mode::Royale,
    },
    Tip {
        id: "ramp",
        keys: "",
        text: "Пандус ведёт на высоту, и с него видно дальше. Стрелять вниз — с края",
        when: |c| c.near(Tile::Ramp),
    },
    Tip {
        id: "fog",
        keys: "",
        text: "Вы видите то, что впереди, и немного вокруг. За углом может ждать враг",
        when: |c| c.alive(),
    },
    Tip {
        id: "span",
        keys: "",
        text: "По мосту и под ним ездят разные танки: друг друга они не видят",
        when: |c| c.near(Tile::Bridge) || c.near(Tile::Tunnel),
    },
    Tip {
        id: "barrel",
        keys: "",
        text: "Красные бочки взрываются: стреляйте, когда рядом враг",
        when: |c| c.near(Tile::Barrel),
    },
    Tip {
        id: "portal",
        keys: "",
        text: "Цветной квадрат — портал: выедете из такого же на другом конце",
        when: |c| [Tile::PortalA, Tile::PortalB, Tile::PortalC].into_iter().any(|t| c.near(t)),
    },
    Tip {
        id: "mend",
        keys: "",
        text: "Зелёный крест чинит танк: стойте на нём и не стреляйте",
        when: |c| c.near(Tile::Repair),
    },
    Tip {
        id: "pickup",
        keys: "",
        text: "Наезжайте на ящики: в них ремонт, щит, урон и другие усиления",
        when: |c| c.alive() && !c.s.pickups.is_empty(),
    },
    Tip {
        id: "build",
        keys: "f",
        text: "F — кирпичный блок перед танком: укройтесь за ним от выстрелов",
        when: |c| c.alive() && c.s.you.blocks > 0,
    },
    Tip {
        id: "calls-menu",
        keys: "g",
        text: "G и цифра — метка команде: приедут и боты. R и цифра — реакция",
        when: |c| c.alive() && c.mode.has_teams(),
    },
    Tip {
        id: "view", keys: "zm", text: "Z — масштаб, M — мини-карта", when: |c| c.alive()
    },
    Tip { id: "help", keys: "?", text: "? — все клавиши и правила", when: |_| true },
];

#[derive(Default)]
pub struct Tips {
    now: Option<(&'static Tip, Instant)>,
    rest_until: Option<Instant>,
}

impl Tips {
    pub fn text(&self) -> Option<&'static str> {
        self.now.map(|(t, _)| t.text)
    }

    /// Игрок нажал клавишу в бою.
    pub fn key(&mut self, code: KeyCode, profile: &mut Profile) {
        let c = match code {
            KeyCode::Char(c) => latin(c),
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => 'w',
            KeyCode::F(1) => '?',
            _ => return,
        };
        for tip in TIPS.iter().filter(|t| t.keys.contains(c)) {
            profile.tips_seen.insert(tip.id.into());
        }
        // Дочитывать подсказку о том, что уже сделано, незачем.
        if self.now.is_some_and(|(t, _)| t.keys.contains(c)) {
            self.now = None;
        }
    }

    pub fn update(&mut self, now: Instant, m: &Match, me: u32, profile: &mut Profile) {
        match &m.snap {
            Some(s) if !profile.tips_off && !matches!(s.phase, Phase::Finished(_)) => {
                self.step(now, &Scene { mode: m.mode, s, me, map: m.map.as_ref() }, profile)
            }
            _ => self.now = None,
        }
    }

    fn step(&mut self, now: Instant, scene: &Scene, profile: &mut Profile) {
        if let Some((tip, since)) = self.now {
            let shown = now.saturating_duration_since(since);
            if shown < SHOW && (tip.when)(scene) {
                return;
            }
            if shown >= READ {
                profile.tips_seen.insert(tip.id.into());
            }
            self.now = None;
            self.rest_until = Some(now + PAUSE);
        }
        if self.rest_until.is_some_and(|t| now < t) {
            return;
        }
        let next = TIPS.iter().find(|t| !profile.tips_seen.contains(t.id) && (t.when)(scene));
        self.now = next.map(|t| (t, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::*;

    fn snapshot() -> Snapshot {
        let you = You {
            team: Team::Red,
            alive: true,
            hp: 4,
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
        Snapshot {
            tick: 0,
            phase: Phase::Playing,
            time_left: 100,
            paused: 0,
            score: [0; 2],
            alive: 2,
            you,
            tanks: vec![],
            bullets: vec![],
            pickups: vec![],
            flags: vec![],
            points: vec![],
            zone: None,
            fx: vec![],
        }
    }

    #[test]
    fn each_tip_comes_once_and_known_keys_are_skipped() {
        let (mut tips, mut p) = (Tips::default(), Profile::default());
        let s = snapshot();
        let scene = Scene { mode: Mode::Ctf, s: &s, me: 1, map: None };
        // Русская раскладка тоже считается: «а» — это F.
        tips.key(KeyCode::Char('а'), &mut p);
        let start = Instant::now();
        let mut shown = vec![];
        for i in 0..400 {
            tips.step(start + Duration::from_millis(500 * i), &scene, &mut p);
            if let Some((t, _)) = tips.now {
                if shown.last() != Some(&t.id) {
                    shown.push(t.id);
                }
            }
        }
        assert_eq!(shown, ["drive", "fire", "goal-ctf", "fog", "calls-menu", "view", "help"]);
        assert!(tips.text().is_none());
    }

    #[test]
    fn pressing_the_key_closes_the_tip() {
        let (mut tips, mut p) = (Tips::default(), Profile::default());
        let s = snapshot();
        let scene = Scene { mode: Mode::Ffa, s: &s, me: 1, map: None };
        let now = Instant::now();
        tips.step(now, &scene, &mut p);
        assert_eq!(tips.now.unwrap().0.id, "drive");
        tips.key(KeyCode::Up, &mut p);
        assert!(tips.text().is_none() && p.tips_seen.contains("drive"));
    }

    #[test]
    fn a_glimpsed_tip_returns_later() {
        let (mut tips, mut p) = (Tips::default(), Profile::default());
        p.tips_seen.extend(TIPS.iter().filter(|t| t.id != "class").map(|t| t.id.to_string()));
        let mut dead = snapshot();
        (dead.you.alive, dead.you.respawn_s) = (false, Some(3));
        let live = snapshot();
        let now = Instant::now();
        let scene = |s| Scene { mode: Mode::Ffa, s, me: 1, map: None };
        tips.step(now, &scene(&dead), &mut p);
        assert_eq!(tips.now.unwrap().0.id, "class");
        tips.step(now + Duration::from_secs(1), &scene(&live), &mut p);
        assert!(tips.now.is_none() && !p.tips_seen.contains("class"));
        tips.step(now + Duration::from_secs(20), &scene(&dead), &mut p);
        assert_eq!(tips.now.unwrap().0.id, "class");
    }
}
