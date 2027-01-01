//! Экран помощи: клавиши, правила режимов, танки, усиления и клетки карты.

use crate::ui::{centered, paint, panel, ACCENT, CYAN, DIM, GREEN, TEXT};
use crate::world::{icon, pickup_color, Icon, Rgb, FAR};
use protocol::*;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph, Wrap};
use ratatui::Frame;

const TITLES: [&str; 5] = ["Клавиши", "Режимы", "Танки", "Усиления", "Карта"];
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
        row("G, затем 1–3", "метка своим: «Атакуем!», «Помогите!», «Держим!»"),
        row("R, затем 1–6", "реакции 👍 😂 😡 💀 🔥 👋"),
        row("Enter  T", "чат всем, чат команде"),
        row("Z  M", "масштаб, мини-карта"),
        row("I  K", "итоги прошлого боя, скачать его запись"),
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

/// Карточка: рисунок и подпись к нему.
struct Card {
    icon: Icon,
    title: String,
    color: Rgb,
    text: String,
}

/// Карточки в `cols` столбцов; возвращает, сколько строк занято.
fn cards(f: &mut Frame, area: Rect, cols: u16, list: Vec<Card>, tick: u32) -> u16 {
    let rows = (list.len() as u16).div_ceil(cols);
    // Крупные рисунки — если хватает места, иначе как на дальнем масштабе.
    let ts = if rows * 3 <= area.height { TILE } else { FAR };
    let (w, h) = (area.width / cols, (ts as u16).div_ceil(2));
    for (i, card) in list.into_iter().enumerate() {
        let (col, row) = (i as u16 / rows, i as u16 % rows);
        let at = Rect { x: area.x + col * w, y: area.y + row * h, width: w, height: h };
        let at = at.intersection(area);
        let side = ts as u16 + 2;
        f.render_widget(Paragraph::new(icon(card.icon, ts, tick)), Rect { width: side.min(at.width), ..at });
        let text = Rect { x: at.x + side, width: at.width.saturating_sub(side + 1), ..at };
        let title = Line::from(paint(card.title, card.color).bold());
        let lines = vec![title, Line::from(paint(card.text, TEXT))];
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), text.intersection(area));
    }
    rows * h
}

fn gun_about(c: Class) -> String {
    let (s, secs) = (c.stats(), |t: u32| t as f32 / TICK_RATE as f32);
    match c {
        Class::Assault => format!("{} выстрелов до перегрева, остывает в паузах", s.burst),
        Class::Medium => format!("Обойма {}, перезарядка {:.1} с", s.burst, secs(s.refill)),
        Class::Mechanic => "Бьёт током вплотную без прицела, чинит своих".into(),
        Class::Sniper => format!("Выстрел раз в {:.1} с", secs(s.cooldown)),
    }
}

fn tanks(f: &mut Frame, area: Rect, tick: u32) -> u16 {
    let cells = |px: i32| (px + TILE / 2) / TILE;
    let card = |c: Class| {
        let s = c.stats();
        let text = format!(
            "HP {}, урон {}. {}. Дальность {}, обзор {} клеток",
            s.hp,
            s.damage,
            gun_about(c),
            cells(s.range),
            cells(s.view)
        );
        Card { icon: Icon::Tank(c), title: format!("{} — {}", c.title(), c.about()), color: ACCENT, text }
    };
    cards(f, area, 1, Class::ALL.into_iter().map(card).collect(), tick)
}

fn pickups(f: &mut Frame, area: Rect, tick: u32) -> u16 {
    let about = |k| match k {
        PickupKind::Repair => "полное здоровье",
        PickupKind::Shield => "держит одно попадание",
        PickupKind::Rapid => "стрельба вдвое чаще",
        PickupKind::Speed => "танк едет быстрее",
        PickupKind::Power => "двойной урон",
        PickupKind::Pierce => "ломает и сталь",
        PickupKind::Ghost => "не видно до выстрела",
        PickupKind::Radar => "видно всех врагов",
        PickupKind::Supplies => "два блока",
    };
    let card = |k: PickupKind| Card {
        icon: Icon::Pickup(k),
        title: k.title().into(),
        color: pickup_color(k),
        text: about(k).into(),
    };
    cards(f, area, 2, PickupKind::ALL.into_iter().map(card).collect(), tick)
}

fn terrain(f: &mut Frame, area: Rect, tick: u32) -> u16 {
    let list = [
        (Icon::Tile(Tile::Brick), "кирпич", "ломается выстрелами"),
        (Icon::Tile(Tile::Steel), "сталь", "ломает бронебой"),
        (Icon::Tile(Tile::Water), "вода", "снаряды пролетают"),
        (Icon::Tile(Tile::Bush), "кусты", "прячут танк"),
        (Icon::Tile(Tile::Barrel), "бочка", "взрыв рядом с врагом"),
        (Icon::Tile(Tile::Bridge), "мост, туннель", "едут и сверху, и снизу"),
        (Icon::High, "высота", "стреляют и видят с края"),
        (Icon::Tile(Tile::Ramp), "пандус", "въезд, видно дальше"),
        (Icon::Tile(Tile::PortalA), "портал", "выезд — у такого же"),
        (Icon::Tile(Tile::Repair), "ремонт", "стойте и не стреляйте"),
        (Icon::Tile(Tile::Road), "дорога", "быстрее, а по грязи — тише"),
        (Icon::Flag, "флаг", "везите на свою базу"),
    ];
    let card = |(icon, title, text): (Icon, &str, &str)| Card {
        icon,
        title: title.into(),
        color: ACCENT,
        text: text.into(),
    };
    cards(f, area, 2, list.into_iter().map(card).collect(), tick)
}

pub fn draw(f: &mut Frame, page: usize, mode: Option<Mode>, releases: bool, tips_on: bool, tick: u32) {
    let area = centered(f.area(), 74, 23);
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
    let used = match page {
        0 | 1 => {
            let body = if page == 0 { keys(releases) } else { modes(mode) };
            f.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), text);
            text.height
        }
        2 => tanks(f, text, tick),
        3 => pickups(f, text, tick),
        _ => terrain(f, text, tick),
    };
    let note = match page {
        2 => "Обзор — вперёд; по бокам и сзади видно вдвое ближе, за стенами не видно вовсе.",
        3 => "Временные усиления действуют 10 секунд.",
        _ => "",
    };
    if used + 1 < text.height {
        let area = Rect { y: text.y + used + 1, height: text.height - used - 1, ..text };
        f.render_widget(Paragraph::new(paint(note, DIM)).wrap(Wrap { trim: true }), area);
    }
    let tips = if tips_on { "вкл" } else { "выкл" };
    let keys = format!("←→ раздел   T подсказки: {tips}   Esc закрыть");
    f.render_widget(Paragraph::new(paint(keys, DIM)).centered(), foot);
}
