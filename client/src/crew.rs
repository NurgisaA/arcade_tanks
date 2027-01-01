//! Свой состав ботов: кто, на каком танке и за какую команду.

use crate::profile::Profile;
use crate::ui::{centered, paint, panel, ACCENT, DIM, GREEN, TEXT};
use crate::world::{BLUE, RED};
use protocol::*;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

const TEAMS: [Team; 2] = [Team::Red, Team::Blue];

/// Где стоит курсор: столбец и строка. Последняя строка — «добавить».
#[derive(Default)]
pub struct Editor {
    column: usize,
    row: usize,
}

/// Номера ботов столбца. Без команд все боты в одном.
fn members(crew: &[BotSpec], mode: Mode, column: usize) -> Vec<usize> {
    let here = |b: &BotSpec| !mode.has_teams() || b.team == TEAMS[column];
    (0..crew.len()).filter(|i| here(&crew[*i])).collect()
}

/// Начальный состав: по три бота за каждую команду.
pub fn usual(skill: Skill) -> Vec<BotSpec> {
    TEAMS.into_iter().flat_map(|team| [BotSpec { team, skill, class: None }; 3]).collect()
}

pub fn summary(crew: &[BotSpec], mode: Mode) -> String {
    let count = |k| members(crew, mode, k).len();
    match mode.has_teams() {
        _ if crew.is_empty() => "без ботов".into(),
        true => format!("красных {}, синих {}", count(0), count(1)),
        false => format!("ботов {}", crew.len()),
    }
}

impl Editor {
    /// Возвращает `false`, когда игрок закончил.
    pub fn key(&mut self, crew: &mut Vec<BotSpec>, mode: Mode, code: KeyCode) -> bool {
        let list = members(crew, mode, self.column);
        self.row = self.row.min(list.len());
        let at = list.get(self.row).copied();
        match code {
            KeyCode::Esc => return false,
            KeyCode::Enter if at.is_some() => return false,
            KeyCode::Up => self.row = (self.row + list.len()) % (list.len() + 1),
            KeyCode::Down => self.row = (self.row + 1) % (list.len() + 1),
            KeyCode::Left | KeyCode::Right | KeyCode::Tab if mode.has_teams() => self.column ^= 1,
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('-') => {
                if let Some(i) = at.or(list.last().copied()) {
                    crew.remove(i);
                }
            }
            // Новый бот — такой же, как под курсором или последний.
            KeyCode::Enter | KeyCode::Char('+' | '=') => self.add(crew, mode, at.or(list.last().copied())),
            KeyCode::Char(' ') => match at {
                Some(i) => {
                    let k = Skill::ALL.iter().position(|s| *s == crew[i].skill).unwrap_or(0);
                    crew[i].skill = Skill::ALL[(k + 1) % Skill::ALL.len()];
                }
                None => self.add(crew, mode, list.last().copied()),
            },
            KeyCode::Char(c) if crate::controls::latin(c) == 'q' => {
                if let Some(i) = at {
                    crew[i].class = match crew[i].class {
                        None => Some(Class::ALL[0]),
                        Some(c) if c == Class::ALL[Class::ALL.len() - 1] => None,
                        Some(c) => Some(c.next()),
                    };
                }
            }
            _ => {}
        }
        self.row = self.row.min(members(crew, mode, self.column).len());
        true
    }

    fn add(&mut self, crew: &mut Vec<BotSpec>, mode: Mode, like: Option<usize>) {
        if crew.len() >= MAX_FILL as usize {
            return;
        }
        let mut bot = like.map_or_else(BotSpec::default, |i| crew[i]);
        let reds = crew.iter().filter(|b| b.team == Team::Red).count();
        // Без команд новичка записываем туда, где меньше: пригодится, если
        // режим сменят на командный.
        bot.team =
            if mode.has_teams() { TEAMS[self.column] } else { TEAMS[(reds * 2 > crew.len()) as usize] };
        crew.push(bot);
        self.row = members(crew, mode, self.column).len();
    }

    pub fn draw(&self, f: &mut Frame, crew: &[BotSpec], mode: Mode) {
        let columns = if mode.has_teams() { 2 } else { 1 };
        let rows = (0..columns).map(|k| members(crew, mode, k).len()).max().unwrap_or(0) as u16;
        let area = centered(f.area(), 66, rows.max(4) + 6);
        f.render_widget(Clear, area);
        let title = format!("Состав ботов: {} из {MAX_FILL}", crew.len());
        let block = panel(&title, GREEN);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [top, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).areas(inner);
        let split: [Rect; 2] = Layout::horizontal([Constraint::Fill(1); 2]).areas(top);
        for (k, half) in split.into_iter().enumerate().take(columns) {
            let (name, col) = match k {
                _ if columns == 1 => ("Боты", ACCENT),
                0 => ("Красные", RED),
                _ => ("Синие", BLUE),
            };
            let list = members(crew, mode, k);
            let mut lines: Vec<Line> = vec![];
            for row in 0..=list.len() {
                let on = k == self.column.min(columns - 1) && row == self.row.min(list.len());
                let text = match list.get(row).map(|i| &crew[*i]) {
                    Some(b) => {
                        let kind = if b.skill == Skill::Neuro {
                            "[AI]".into()
                        } else {
                            format!("[BOT] {}", one(b.skill))
                        };
                        format!("{kind} · {}", b.class.map_or("любой танк", Class::title))
                    }
                    None if crew.len() >= MAX_FILL as usize => break,
                    None => "+ добавить".into(),
                };
                let line =
                    paint(format!("{} {text}", if on { "▶" } else { " " }), if on { ACCENT } else { TEXT });
                lines.push(Line::from(if on { line.bold() } else { line }));
            }
            // Курсор всегда на экране, даже если окно низкое.
            let area = if columns == 1 { top } else { half };
            let block = panel(name, col);
            let height = block.inner(area).height as usize;
            let skip = (self.row + 1).saturating_sub(height).min(lines.len().saturating_sub(height));
            let skip = if k == self.column.min(columns - 1) { skip } else { 0 };
            f.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)).block(block), area);
        }
        let hints = [
            "Пробел — уровень, Q — танк, + и − — добавить и убрать",
            if columns == 2 {
                "←→ — команда, Enter — готово"
            } else {
                "Enter — готово"
            },
        ];
        f.render_widget(Paragraph::new(hints.map(|h| Line::from(paint(h, DIM)).centered()).to_vec()), foot);
    }
}

fn one(s: Skill) -> &'static str {
    match s {
        Skill::Easy => "лёгкий",
        Skill::Normal => "средний",
        Skill::Hard => "сложный",
        Skill::Neuro => "нейросеть",
    }
}

/// Состав для сервера.
pub fn bots(profile: &Profile, own: bool, fill: u8) -> Bots {
    if own {
        Bots::Exact(profile.crew.clone())
    } else {
        Bots::Fill { count: fill, skill: profile.skill }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_changes_only_its_team() {
        let mut crew = usual(Skill::Normal);
        let mut e = Editor::default();
        let mut press = |crew: &mut Vec<BotSpec>, mode, keys: &[KeyCode]| {
            keys.iter().for_each(|k| assert!(e.key(crew, mode, *k)));
        };
        use KeyCode::*;
        // Синим — ещё один, и он нейросеть на снайпере.
        press(&mut crew, Mode::Teams, &[Right, Down, Down, Char('+'), Up, Char(' '), Char(' ')]);
        press(&mut crew, Mode::Teams, &[Char('q'), Char('й'), Char('q')]);
        let blue: Vec<_> = crew.iter().filter(|b| b.team == Team::Blue).collect();
        assert_eq!((crew.len(), blue.len()), (7, 4));
        assert_eq!((blue[3].skill, blue[3].class), (Skill::Neuro, Some(Class::Sniper)));
        press(&mut crew, Mode::Teams, &[Left, Char('-'), Char('-'), Char('-'), Char('-')]);
        assert_eq!(summary(&crew, Mode::Teams), "красных 0, синих 4");
        assert_eq!(summary(&crew, Mode::Ffa), "ботов 4");
        (0..30).for_each(|_| press(&mut crew, Mode::Ffa, &[Char('+')]));
        assert_eq!(crew.len(), MAX_FILL as usize);
        assert_eq!(
            crew.iter().filter(|b| b.team == Team::Red).count(),
            MAX_FILL as usize / 2,
            "команды равны"
        );
        assert!(!e.key(&mut crew, Mode::Ffa, Esc));
    }
}
