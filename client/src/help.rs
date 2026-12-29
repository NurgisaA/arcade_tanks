//! Экран помощи: клавиши, правила режимов, танки и усиления.

use crate::ui::{centered, paint, panel, ACCENT, CYAN, DIM, GREEN, TEXT};
use crate::world::pickup_color;
use protocol::*;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};
use ratatui::Frame;

const TITLES: [&str; 4] = ["Клавиши", "Режимы", "Танки", "Усиления"];
pub const PAGES: usize = TITLES.len();

fn row(key: &str, what: &str) -> Line<'static> {
    Line::from(vec![paint(format!("{key:<15}"), ACCENT).bold(), paint(what, TEXT)])
}

fn keys(releases: bool) -> Vec<Line<'static>> {
    let mut l =
        vec![row("WASD, стрелки", if releases { "ехать, пока нажато" } else { "ехать до остановки" })];
    if !releases {
        l.push(row("X", "стоп"));
    }
    l.extend([
        row("Пробел", "огонь"),
        row("F", "кирпичный блок перед танком"),
        row("Q", "сменить класс со следующего появления"),
        row("G  H  V", "«Атакуем!», «Помогите!», «Держим!» — своим"),
        row("Enter  T", "чат всем, чат команде"),
        row("Z  M", "масштаб, мини-карта"),
        row("1–6", "реакции"),
        row("Esc", "выйти из боя"),
    ]);
    l
}

fn modes(current: Option<Mode>) -> Vec<Line<'static>> {
    let about = |m| match m {
        Mode::Ffa => "15 убийств или лучший счёт через 5 минут.",
        Mode::Teams => "30 убийств на команду. По своим огонь отключён.",
        Mode::Ctf => "Привезите чужой флаг на базу 3 раза. Свой должен быть на месте.",
        Mode::Control => "Стойте в круге без врагов, и точка ваша. Очки идут, пока вы её держите.",
        Mode::Royale => "Одна жизнь, зона сужается. Побеждает последний.",
    };
    let mut l = vec![];
    for m in Mode::ALL {
        let here = current == Some(m);
        let mut title = vec![paint(m.title(), if here { GREEN } else { ACCENT }).bold()];
        if here {
            title.push(paint("  ◀ сейчас", GREEN));
        }
        l.extend([Line::from(title), Line::from(paint(format!("  {}", about(m)), TEXT))]);
    }
    l
}

fn tanks() -> Vec<Line<'static>> {
    let cells = |px: i32| (px + TILE / 2) / TILE;
    let mut l = vec![Line::from(paint(
        format!("{:<11}{:>4}{:>6}{:>9}{:>11}{:>7}", "", "HP", "урон", "выстрел", "дальность", "обзор"),
        DIM,
    ))];
    for c in Class::ALL {
        let s = c.stats();
        let reload = format!("{:.1} с", s.cooldown as f32 / 30.0);
        l.push(Line::from(vec![
            paint(format!("{:<11}", c.title()), ACCENT).bold(),
            paint(
                format!("{:>4}{:>6}{reload:>9}{:>11}{:>7}", s.hp, s.damage, cells(s.range), cells(s.view)),
                TEXT,
            ),
        ]));
    }
    l.extend([
        Line::default(),
        Line::from(paint("Дальность и обзор — в клетках. Дальше обзора врагов не видно.", DIM)),
        Line::from(paint("Штурмовик самый быстрый, снайпер самый медленный.", DIM)),
        Line::from(paint("Кирпич ломается выстрелами, сталь — только бронебоем.", DIM)),
    ]);
    l
}

fn pickups() -> Vec<Line<'static>> {
    let about = |k| match k {
        PickupKind::Repair => "полное здоровье",
        PickupKind::Shield => "поглощает одно попадание",
        PickupKind::Rapid => "выстрелы вдвое чаще",
        PickupKind::Speed => "танк едет быстрее",
        PickupKind::Power => "двойной урон",
        PickupKind::Pierce => "снаряды ломают и кирпич, и сталь",
        PickupKind::Ghost => "враги вас не видят, пока не стреляете",
        PickupKind::Radar => "видно всех врагов на карте",
        PickupKind::Supplies => "два блока для укреплений",
    };
    let line = |k: PickupKind| -> Line<'static> {
        let title: Span = paint(format!("{:<12}", k.title()), pickup_color(k)).bold();
        Line::from(vec![title, paint(about(k), TEXT)])
    };
    let mut l: Vec<_> = PickupKind::ALL.into_iter().map(line).collect();
    l.push(Line::from(paint("Временные действуют 10 секунд.", DIM)));
    l
}

pub fn draw(f: &mut Frame, page: usize, mode: Option<Mode>, releases: bool, tips_on: bool) {
    let body = match page {
        0 => keys(releases),
        1 => modes(mode),
        2 => tanks(),
        _ => pickups(),
    };
    let area = centered(f.area(), 74, 17);
    f.render_widget(Clear, area);
    let title =
        if mode.is_some() { "Помощь (бой продолжается)" } else { "Помощь" };
    let block = panel(title, CYAN);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [tabs, _, text, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let tab = |(i, t): (usize, &&str)| {
        let s = paint(format!(" {t} "), if i == page { ACCENT } else { DIM });
        if i == page {
            s.bold().underlined()
        } else {
            s
        }
    };
    f.render_widget(Line::from(TITLES.iter().enumerate().map(tab).collect::<Vec<_>>()), tabs);
    f.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), text);
    let tips = if tips_on { "вкл" } else { "выкл" };
    let keys = format!("←→ раздел   T подсказки: {tips}   Esc закрыть");
    f.render_widget(Paragraph::new(paint(keys, DIM)).centered(), foot);
}
