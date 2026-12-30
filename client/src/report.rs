//! Итоги боя: таблица после матча и в конце записи.

use crate::ui::{centered, paint, panel, ACCENT, DIM, GREEN, TEXT};
use crate::world::{BLUE, RED};
use protocol::{clean_text, Mode, Report, ReportRow, Team, Winner, MAX_TITLE};
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

struct Column {
    title: &'static str,
    width: usize,
    value: fn(&ReportRow) -> Option<u32>,
    /// Отмечать ли лучшего.
    best: bool,
}

fn columns(mode: Mode) -> Vec<Column> {
    let c = |title, width, value, best| Column { title, width, value, best };
    let mut list =
        vec![c("Убил", 5, |r| Some(r.kills as u32), true), c("Погиб", 6, |r| Some(r.deaths as u32), false)];
    match mode {
        Mode::Ctf => list.push(c("Флаги", 6, |r| Some(r.captures as u32), true)),
        Mode::Control => list.push(c("Точки", 6, |r| Some((r.captures + r.assists) as u32), true)),
        Mode::Royale => {
            list.remove(1);
            list.push(c("Прожил", 7, |r| r.fell.map(|s| s as u32), false));
        }
        _ => {}
    }
    // По порядку важности: на узком экране последние не поместятся.
    list.extend([
        c("Метк.%", 7, |r| r.accuracy(), true),
        c("Урон", 5, |r| Some(r.dealt as u32), true),
        c("Получ.", 7, |r| Some(r.taken as u32), false),
        c("Ящики", 6, |r| Some(r.picked as u32), true),
        c("Блоки", 6, |r| Some(r.built as u32), true),
    ]);
    list
}

pub fn draw(f: &mut Frame, area: Rect, r: &Report, me: &str, note: Line<'static>) {
    let (text, col) = match &r.winner {
        Winner::Draw => ("Ничья".to_string(), DIM),
        Winner::Team(Team::Red) => ("Победили красные!".into(), RED),
        Winner::Team(_) => ("Победили синие!".into(), BLUE),
        Winner::Player(n) if n == me => ("Вы победили!".into(), GREEN),
        Winner::Player(n) => (format!("Победитель: {}", clean_text(n, MAX_TITLE)), ACCENT),
    };
    let mut room = (area.width as usize).saturating_sub(4 + 18);
    let list: Vec<Column> = columns(r.mode)
        .into_iter()
        .take_while(|c| {
            let fits = room >= c.width;
            room = room.saturating_sub(c.width);
            fits
        })
        .collect();
    let best: Vec<u32> =
        list.iter().map(|c| r.rows.iter().filter_map(|x| (c.value)(x)).max().unwrap_or(0)).collect();

    let mut head = vec![paint(text, col).bold()];
    if r.mode.has_teams() {
        head.extend([
            paint("   ", DIM),
            paint(r.score[0].to_string(), RED).bold(),
            paint(" : ", DIM),
            paint(r.score[1].to_string(), BLUE).bold(),
        ]);
    }
    head.push(paint(
        format!("   {} · {}:{:02}", clean_text(&r.map, protocol::MAX_MAP_NAME), r.secs / 60, r.secs % 60),
        DIM,
    ));
    let mut lines = vec![Line::from(head).centered(), Line::default()];
    let mut titles = vec![paint(format!("{:24}", ""), DIM)];
    titles.extend(list.iter().map(|c| paint(format!("{:>w$}", c.title, w = c.width), DIM)));
    lines.push(titles.into());
    let height = (area.height as usize).saturating_sub(7).max(1);
    for (k, row) in r.rows.iter().take(height).enumerate() {
        let name = clean_text(&row.name, MAX_TITLE);
        let mine = row.name == me;
        let color = match row.team {
            Team::Red => RED,
            Team::Blue => BLUE,
            Team::Solo if mine => GREEN,
            Team::Solo => TEXT,
        };
        let mark = if mine { "►" } else { " " };
        let mut spans = vec![
            paint(format!("{mark}{:>2}. ", k + 1), if mine { ACCENT } else { DIM }),
            paint(format!("{name:<19}"), color).bold(),
        ];
        for (c, top) in list.iter().zip(&best) {
            let v = (c.value)(row);
            let shown = match v {
                Some(v) if c.title == "Прожил" => format!("{}:{:02}", v / 60, v % 60),
                Some(v) => v.to_string(),
                None if c.title == "Прожил" => "жив".into(),
                None => "—".into(),
            };
            let first = c.best && *top > 0 && v == Some(*top);
            let s = paint(format!("{shown:>w$}", w = c.width), if first { ACCENT } else { TEXT });
            spans.push(if first { s.bold() } else { s });
        }
        lines.push(spans.into());
    }
    lines.extend([Line::default(), note.centered()]);
    let w = 24 + list.iter().map(|c| c.width).sum::<usize>() + 4;
    let r = centered(area, w.max(46) as u16, lines.len() as u16 + 2);
    f.render_widget(Clear, r);
    f.render_widget(Paragraph::new(lines).block(panel("Итоги боя", col)), r);
}
