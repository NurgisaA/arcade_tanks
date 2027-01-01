//! Экраны и панели.

use crate::app::{App, Chat, Match, Menu, Save, Screen};
use crate::profile::Zoom;
use crate::world::{self, color, pickup_color, player_color, Rgb, BLUE, RED};
use crate::{crew, help, points, preview, report};
use protocol::*;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Row, Table, TableState, Wrap};
use ratatui::Frame;

const BG: Rgb = [16, 16, 24];
const PANEL: Rgb = [22, 23, 34];
pub const TEXT: Rgb = [214, 218, 232];
pub const DIM: Rgb = [120, 126, 150];
pub const ACCENT: Rgb = [255, 190, 70];
pub const GREEN: Rgb = [100, 225, 130];
pub const CYAN: Rgb = [90, 220, 250];
const PINK: Rgb = [250, 120, 190];

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    f.buffer_mut().set_style(area, Style::new().bg(color(BG)).fg(color(TEXT)));
    if f.area().width < 60 || f.area().height < 18 {
        let text = "Увеличьте окно терминала\n(минимум 60×18, лучше 120×40)";
        f.render_widget(Paragraph::new(text).centered().fg(color(ACCENT)), f.area());
        return;
    }
    match &app.screen {
        Screen::Connect => connect(f, app),
        Screen::Lobby => lobby(f, app),
        Screen::Game(m) => game(f, app, m),
    }
    if let Some(page) = app.help {
        let mode = if let Screen::Game(m) = &app.screen { Some(m.mode) } else { None };
        let tick = (app.started.elapsed().as_millis() / 33) as u32;
        help::draw(f, page, mode, app.controls.releases, !app.profile.tips_off, tick);
    }
    if let Some((_, text)) = &app.notice {
        let len = text.chars().count() as u16;
        let w = (len + 4).min(area.width - 4);
        // +1 строка про запас: перенос идёт по словам.
        let h = if len + 4 <= w { 3 } else { len / (w - 4) + 4 };
        let area = Rect { x: (area.width - w) / 2, y: area.height - h - 1, width: w, height: h };
        f.render_widget(Clear, area);
        let p = Paragraph::new(text.as_str()).wrap(Wrap { trim: true }).centered();
        f.render_widget(p.block(panel("Внимание", RED)), area);
    }
}

pub fn panel(title: &str, col: Rgb) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color(col)))
        .title(Span::from(format!(" {title} ")).bold().fg(color(col)))
        .style(Style::new().bg(color(PANEL)).fg(color(TEXT)))
}

pub fn paint(s: impl Into<String>, c: Rgb) -> Span<'static> {
    Span::from(s.into()).fg(color(c))
}

pub fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let (w, h) = (w.min(area.width), h.min(area.height));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

/// Подсказки вида « Enter войти  Esc выход ».
fn hints(f: &mut Frame, area: Rect, items: &[(&str, &str)]) {
    let mut spans = vec![Span::from(" ")];
    for (key, what) in items {
        spans.push(Span::from(format!(" {key} ")).bold().fg(color(BG)).bg(color(ACCENT)));
        spans.push(paint(format!(" {what}  "), DIM));
    }
    f.render_widget(Line::from(spans), area);
}

// ---------------------------------------------------------------- вход

fn logo(buf: &mut Buffer, area: Rect) {
    // Буквы 5×6 пикселей: Т А Н Ч И К И.
    const FONT: [[u8; 6]; 7] = [
        [0b11111, 0b11111, 0b00100, 0b00100, 0b00100, 0b00100],
        [0b01110, 0b11011, 0b10001, 0b11111, 0b10001, 0b10001],
        [0b10001, 0b10001, 0b11111, 0b11111, 0b10001, 0b10001],
        [0b10001, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001],
        [0b10001, 0b10011, 0b10101, 0b10101, 0b11001, 0b10001],
        [0b10001, 0b10010, 0b11100, 0b11100, 0b10010, 0b10001],
        [0b10001, 0b10011, 0b10101, 0b10101, 0b11001, 0b10001],
    ];
    let on = |x: u16, y: usize| {
        let (letter, col) = (x / 6, x % 6);
        col < 5 && FONT[letter as usize][y] >> (4 - col) & 1 == 1
    };
    let x0 = area.x + area.width.saturating_sub(41) / 2;
    for x in 0..41u16 {
        let t = x as f32 / 40.0;
        let col = |k: f32| color([255, (200.0 - 120.0 * t * k) as u8, (60.0 + 130.0 * t) as u8]);
        for row in 0..3 {
            let (top, bottom) = (on(x, row * 2), on(x, row * 2 + 1));
            let symbol = match (top, bottom) {
                (true, true) => "█",
                (true, false) => "▀",
                (false, true) => "▄",
                _ => continue,
            };
            if let Some(cell) = buf.cell_mut((x0 + x, area.y + row as u16)) {
                cell.set_symbol(symbol).set_fg(col(0.7 + row as f32 * 0.15));
            }
        }
    }
}

fn field(label: &str, value: &str, active: bool) -> Line<'static> {
    let mark = if active { "▶ " } else { "  " };
    let mut spans = vec![paint(mark, ACCENT), paint(format!("{label:<8}"), DIM)];
    spans.push(paint(value, if active { [255; 3] } else { TEXT }).bold());
    if active {
        spans.push(paint("▏", ACCENT));
    }
    Line::from(spans)
}

fn connect(f: &mut Frame, app: &App) {
    let [_, head, sub, body, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(4),
        Constraint::Length(1),
        Constraint::Min(8),
        Constraint::Length(1),
    ])
    .areas(f.area());
    logo(f.buffer_mut(), head);
    f.render_widget(Paragraph::new(paint("сетевая аркада в терминале", DIM)).centered(), sub);

    if let Some(v) = &app.update {
        let lines = vec![
            Line::from(paint(format!("Вышла версия {v}, у вас {}", update::CURRENT), GREEN).bold())
                .centered(),
            Line::from(paint(update::PAGE, CYAN)).centered(),
        ];
        let area = Rect { y: body.y, height: 2.min(body.height), ..body };
        f.render_widget(Paragraph::new(lines), area);
    }
    let servers = app.finder.list();
    let area = centered(body, 58, 8 + servers.len().max(1 + 2 * app.finder.quiet() as usize) as u16);
    let mut lines = vec![
        Line::default(),
        field("Имя", &app.profile.name, app.field == 0),
        field("Адрес", &app.profile.address, app.field == 1),
        Line::default(),
        Line::from(paint("  Серверы в локальной сети:", CYAN)),
    ];
    if servers.is_empty() {
        lines.push(Line::from(paint("  поиск…", DIM)));
        if app.finder.quiet() {
            lines.push(Line::from(paint("  Никто не отвечает. Сервер запущен? Открыт ли на нём", DIM)));
            lines.push(Line::from(paint("  порт UDP 7878? Можно ввести и адрес сервера выше.", DIM)));
        }
    }
    let selected = app.field.min(1 + servers.len());
    for (i, (addr, ad)) in servers.iter().enumerate() {
        let active = selected == i + 2;
        let place =
            if app.finder.is_own(addr) { "этот компьютер".into() } else { addr.to_string() };
        lines.push(Line::from(vec![
            paint(if active { "▶ " } else { "  " }, ACCENT),
            paint(ad.name.clone(), if active { [255; 3] } else { GREEN }).bold(),
            paint(format!("  {place}  "), DIM),
            if ad.version == VERSION {
                paint(format!("онлайн: {}", ad.players), CYAN)
            } else {
                paint("другая версия", RED)
            },
        ]));
    }
    if app.connecting.is_some() || app.conn.is_some() {
        lines.push(Line::from(paint("Подключение…", ACCENT)).centered());
    }
    f.render_widget(Paragraph::new(lines).block(panel("Вход", ACCENT)), area);
    if let Some((address, key)) = &app.untrusted {
        let lines = vec![
            Line::from(paint(address.clone(), TEXT).bold()).centered(),
            Line::from("По этому адресу отвечает не тот сервер, что раньше."),
            Line::from("Так бывает после переустановки сервера или смены адреса,"),
            Line::from("но так же выглядит и подмена. Сверьте код с хозяином:"),
            Line::from(paint(crate::app::code_of(key), ACCENT).bold()).centered(),
            Line::from(paint("Ваш прежний аккаунт этому серверу не показан.", DIM)),
        ];
        let area = centered(f.area(), 62, 8);
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(lines).block(panel("Ключ сервера изменился", RED)), area);
        return hints(f, foot, &[("Y", "доверять новому"), ("Esc", "отмена")]);
    }
    hints(f, foot, &[("↑↓", "выбор"), ("Enter", "играть"), ("?", "помощь"), ("Esc", "выход")]);
}

// ---------------------------------------------------------------- лобби

fn mode_color(m: Mode) -> Rgb {
    match m {
        Mode::Ffa => ACCENT,
        Mode::Teams => CYAN,
        Mode::Ctf => GREEN,
        Mode::Control => [255, 150, 70],
        Mode::Royale => PINK,
    }
}

fn team_choice(t: Team) -> &'static str {
    match t {
        Team::Solo => "любая",
        Team::Red => "красные",
        Team::Blue => "синие",
    }
}

fn lobby(f: &mut Frame, app: &App) {
    let [top, body, foot] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(5), Constraint::Length(1)]).areas(f.area());
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(body);
    let [rooms_area, chat_area] =
        Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(left);

    f.render_widget(
        Line::from(vec![
            paint(" ■ ТАНЧИКИ ", ACCENT).bold(),
            paint(format!(" {} ", app.server), CYAN),
            paint(format!(" {} ", app.name), GREEN).bold(),
            paint(app.update.as_ref().map_or(String::new(), |v| format!(" ⬆ вышла версия {v} ")), ACCENT)
                .bold(),
            ping(app),
            paint(
                format!(
                    " танк: {} — {}, обзор {} кл. ",
                    app.profile.class.title(),
                    app.profile.class.about(),
                    app.profile.class.stats().view / TILE
                ),
                PINK,
            ),
        ]),
        top,
    );

    let lobby = &app.lobby;
    let rows = lobby.rooms.iter().map(|r| {
        Row::new(vec![
            Line::from(paint(r.name.clone(), TEXT)),
            Line::from(paint(r.mode.title(), mode_color(r.mode))),
            Line::from(vec![
                paint(format!("{}/{}", r.humans, r.max), if r.humans > 0 { GREEN } else { DIM }),
                paint(format!(" +{} бот.", r.bots), DIM),
            ]),
            Line::from(if r.playing { paint("бой", RED) } else { paint("сбор", DIM) }),
        ])
    });
    let widths = [Constraint::Min(10), Constraint::Length(18), Constraint::Length(13), Constraint::Length(5)];
    let table = Table::new(rows, widths)
        .header(Row::new(["Комната", "Режим", "Игроки", ""]).fg(color(DIM)))
        .row_highlight_style(Style::new().bg(color([52, 56, 84])).bold())
        .highlight_symbol(Span::from("▶ ").fg(color(ACCENT)))
        .block(panel("Комнаты", ACCENT).title_bottom(match lobby.rooms.get(lobby.selected) {
            Some(r) => {
                let mut notes = vec![];
                if r.mode.has_teams() {
                    let team = app.profile.team;
                    let text = format!(" команда: ◀ {} ▶ ", team_choice(team));
                    notes.push(paint(text, if team == Team::Solo { TEXT } else { team_color(team) }).bold());
                }
                if r.bots > 0 {
                    notes
                        .push(paint(format!(" боты: {} ", r.skill.map_or("свой состав", Skill::title)), DIM));
                }
                if !r.rated {
                    notes.push(paint(" карта игрока, без рейтинга ", PINK));
                }
                Line::from(notes)
            }
            None => Line::default(),
        }));
    let mut state = TableState::default().with_selected(Some(lobby.selected));
    f.render_stateful_widget(table, rooms_area, &mut state);

    if chat_area.width >= 60 {
        // Самое длинное имя, пробел и самое длинное название комнаты.
        let width = (chat_area.width / 2).min((MAX_NAME + 1 + MAX_ROOM_NAME + 2) as u16);
        let [chat_area, online_area] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(width)]).areas(chat_area);
        chat_box(f, chat_area, &app.chat, "Чат лобби");
        online(f, online_area, app);
    } else {
        // Для списка тесно: хватит и числа.
        chat_box(f, chat_area, &app.chat, &format!("Чат лобби · онлайн: {}", lobby.online_total));
    }
    // Превью карты выбранной комнаты — под таблицей лидеров.
    let room = lobby.rooms.get(lobby.selected);
    let max = (right.height * 9 / 20).max(8) - 2;
    let height = match app.room_preview() {
        Some(map) => preview::rows(map, right.width - 2, max) + 2,
        None => max + 2,
    };
    let [top_area, map_area] =
        Layout::vertical([Constraint::Min(5), Constraint::Length(height)]).areas(right);
    leaderboard(f, top_area, app);
    let title = room.map_or("Карта".into(), |r| format!("{} {}×{}", r.map, r.size.0, r.size.1));
    let block = panel(&title, GREEN);
    let inner = block.inner(map_area);
    f.render_widget(block, map_area);
    match app.room_preview() {
        Some(map) => preview::draw(f.buffer_mut(), inner, map, room.map(|r| r.mode)),
        None => f.render_widget(Paragraph::new(paint("загрузка…", DIM)).centered(), inner),
    }
    hints(
        f,
        foot,
        &[
            ("↑↓", "выбор"),
            ("←→", "команда"),
            ("Enter", "войти"),
            ("Q", "танк"),
            ("N", "создать"),
            ("?", "помощь"),
            ("T", "чат"),
            ("Esc", "отключиться"),
        ],
    );

    if let Some(c) = &lobby.create {
        let maps = app.map_choices(c);
        let option = &maps[c.map.min(maps.len() - 1)];
        let map = option.title.as_str();
        // Высота постоянная, чтобы окно не прыгало при перелистывании карт.
        let area = centered(f.area(), 58, 12 + f.area().height.saturating_sub(15).min(18));
        f.render_widget(Clear, area);
        let fill = if c.fill == 0 {
            "без ботов".into()
        } else {
            format!("до {} участников", c.fill)
        };
        let mode = Mode::ALL[c.mode];
        let (crew, fill, level) = if c.own {
            let list = format!("свой: {}", crew::summary(&app.profile.crew, mode));
            (list, "по составу".into(), "по составу")
        } else {
            ("авто".to_string(), fill, app.profile.skill.title())
        };
        let arrows = |s: &str, on: bool| if on { format!("◀ {s} ▶") } else { s.to_string() };
        let own = |s: &str, on: bool| if c.own { s.to_string() } else { arrows(s, on) };
        let hint = if c.field == 2 {
            "Пробел — выбрать ботов, Enter — создать"
        } else {
            "Enter — создать, Esc — отмена"
        };
        let lines = vec![
            Line::default(),
            field("Имя", &c.name, c.field == 0),
            field("Режим", &arrows(Mode::ALL[c.mode].title(), c.field == 1), c.field == 1),
            field("Состав", &arrows(&crew, c.field == 2), c.field == 2),
            field("Боты", &own(&fill, c.field == 3), c.field == 3),
            field("Уровень", &own(level, c.field == 4), c.field == 4),
            field("Карта", &arrows(map, c.field == 5), c.field == 5),
            if Mode::ALL[c.mode].has_teams() {
                field("Команда", &arrows(team_choice(app.profile.team), c.field == 6), c.field == 6)
            } else {
                field("Команда", "каждый за себя", c.field == 6)
            },
            Line::default(),
            Line::from(paint(hint, DIM)).centered(),
        ];
        let used = lines.len() as u16;
        let block = panel("Новая комната", GREEN);
        let inner = block.inner(area);
        f.render_widget(Paragraph::new(lines).block(block), area);
        let picture = Rect { y: inner.y + used, height: inner.height.saturating_sub(used), ..inner };
        match app.new_room_preview(&option.choice) {
            Some(m) => preview::draw(f.buffer_mut(), picture, &m, Some(Mode::ALL[c.mode])),
            None => {
                let text = match option.choice {
                    MapChoice::Random(_) => "\nкаждый раунд — новая карта",
                    _ => "\nзагрузка…",
                };
                f.render_widget(Paragraph::new(paint(text, DIM)).centered(), picture);
            }
        }
        if let Some(e) = &c.editor {
            e.draw(f, &app.profile.crew, mode);
        }
    }
}

/// Кто подключён к серверу и где он сейчас.
fn online(f: &mut Frame, area: Rect, app: &App) {
    let lobby = &app.lobby;
    let title = format!("Игроки онлайн: {}", lobby.online_total);
    let block = panel(&title, GREEN);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let height = inner.height as usize;
    let fits = if lobby.online_total > height { height.saturating_sub(1) } else { height };
    let shown = fits.min(lobby.online.len());
    let mut rows: Vec<Row> = (lobby.online[..shown].iter())
        .map(|p| {
            let me = p.name == app.name;
            let name = paint(p.name.clone(), if me { GREEN } else { TEXT });
            let place = match p.room {
                None => Line::from(paint("в лобби", DIM)),
                Some(id) => match lobby.rooms.iter().find(|r| r.id == id) {
                    // Общие комнаты называются одинаково, поэтому режим первым.
                    Some(r) => Line::from(vec![
                        paint(format!("{} ", r.mode.title()), mode_color(r.mode)),
                        paint(r.name.clone(), DIM),
                    ]),
                    None => Line::from(paint(format!("комната {id}"), DIM)),
                },
            };
            Row::new([Line::from(if me { name.bold() } else { name }), place])
        })
        .collect();
    if lobby.online_total > shown {
        rows.push(Row::new([paint(format!("и ещё {}", lobby.online_total - shown), DIM)]));
    }
    let widths = [Constraint::Length(MAX_NAME as u16), Constraint::Min(0)];
    f.render_widget(Table::new(rows, widths), inner);
}

fn leaderboard(f: &mut Frame, area: Rect, app: &App) {
    let row = |e: &LeaderEntry| {
        let medal = match e.rank {
            1 => [255, 215, 80],
            2 => [205, 212, 225],
            3 => [220, 150, 90],
            _ => DIM,
        };
        let me = e.name == app.name;
        let name = paint(e.name.clone(), if me { GREEN } else { TEXT });
        Row::new(vec![
            Line::from(paint(e.rank.to_string(), medal).bold()),
            Line::from(if me { name.bold() } else { name }),
            Line::from(paint(e.points.to_string(), ACCENT)),
            Line::from(format!("{}/{}", e.kills, e.deaths)),
            Line::from(paint(e.wins.to_string(), CYAN)),
        ])
    };
    let mut rows: Vec<Row> = app.lobby.top.iter().map(row).collect();
    if let Some(you) = app.lobby.you.as_ref().filter(|y| !app.lobby.top.iter().any(|e| e.rank == y.rank)) {
        rows.push(row(you));
    }
    let block = panel("★ Таблица лидеров", [255, 215, 80]);
    if rows.is_empty() {
        let text = "\nПока пусто.\nОчки даются за бои\nпротив живых игроков.";
        f.render_widget(Paragraph::new(text).centered().fg(color(DIM)).block(block), area);
        return;
    }
    let widths = [
        Constraint::Length(4),
        Constraint::Min(8),
        Constraint::Length(6),
        Constraint::Length(8),
        Constraint::Length(6),
    ];
    let header = Row::new(["#", "Игрок", "Очки", "У/С", "Побед"]).fg(color(DIM));
    f.render_widget(Table::new(rows, widths).header(header).block(block), area);
}

fn ping(app: &App) -> Span<'static> {
    match app.ping {
        Some(p) => paint(
            format!(" {p} мс "),
            if p < 60 {
                GREEN
            } else if p < 150 {
                ACCENT
            } else {
                RED
            },
        ),
        None => paint(" … ", DIM),
    }
}

fn team_color(t: Team) -> Rgb {
    match t {
        Team::Solo => ACCENT,
        Team::Red => RED,
        Team::Blue => BLUE,
    }
}

fn chat_box(f: &mut Frame, area: Rect, chat: &Chat, title: &str) {
    let block = panel(title, if chat.open.is_some() { GREEN } else { CYAN });
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width.max(10) as usize;
    let mut lines: Vec<Line> = vec![];
    for l in chat.lines.iter().rev().take(inner.height as usize).rev() {
        let mut spans = vec![];
        if l.scope == ChatScope::Team {
            spans.push(paint("[команда] ", PINK));
        }
        spans.push(paint(format!("{}: ", l.from), team_color(l.team)).bold());
        let used: usize = spans.iter().map(Span::width).sum();
        // Перенос по ширине: первая строка короче из-за имени автора.
        let mut room = width.saturating_sub(used).max(1);
        let mut part = String::new();
        for ch in l.text.chars() {
            let w = Span::raw(ch.to_string()).width();
            if w > room {
                spans.push(paint(std::mem::take(&mut part), TEXT));
                lines.push(Line::from(std::mem::take(&mut spans)));
                room = width;
            }
            part.push(ch);
            room = room.saturating_sub(w);
        }
        spans.push(paint(part, TEXT));
        lines.push(Line::from(spans));
    }
    if let Some(team_only) = chat.open {
        let label = if team_only { "Команде> " } else { "Всем> " };
        // Показываем хвост длинной строки, чтобы курсор был виден.
        let mut tail = String::new();
        let mut room = width.saturating_sub(label.chars().count() + 1);
        for ch in chat.input.chars().rev() {
            let w = Span::raw(ch.to_string()).width();
            if w > room {
                break;
            }
            room -= w;
            tail.insert(0, ch);
        }
        let label_color = if team_only { PINK } else { GREEN };
        lines.push(Line::from(vec![
            paint(label, label_color).bold(),
            paint(tail, [255; 3]),
            paint("▏", ACCENT),
        ]));
    }
    let skip = lines.len().saturating_sub(inner.height as usize);
    f.render_widget(Paragraph::new(lines.split_off(skip)), inner);
}

// ---------------------------------------------------------------- бой

fn game(f: &mut Frame, app: &App, m: &Match) {
    let [top, body, foot] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(5), Constraint::Length(1)]).areas(f.area());
    let side = if body.width >= 100 { 32 } else { 26 };
    let [left, right] = Layout::horizontal([Constraint::Min(30), Constraint::Length(side)]).areas(body);
    let chat_h = if left.height >= 36 { 8 } else { 5 };
    let [field, chat] = Layout::vertical([Constraint::Min(5), Constraint::Length(chat_h)]).areas(left);

    match app.profile.zoom {
        Zoom::Big => app.gfx.draw(f.buffer_mut(), field, m, app.me, true),
        Zoom::Near => app.gfx.draw(f.buffer_mut(), field, m, app.me, false),
        // Zoom::Far => world::draw(f.buffer_mut(), field, m, app.me, app.truecolor),
    }
    let title =
        if m.mode.has_teams() { "Чат: Enter — всем, T — команде" } else { "Чат: Enter" };
    chat_box(f, chat, &app.chat, title);
    let stop: &[(&str, &str)] = if app.controls.releases { &[] } else { &[("X", "стоп")] };
    let teams = m.mode.has_teams();
    let narrow = foot.width < 100;
    let drive = if narrow || teams { ("WASD", "ход") } else { ("WASD/←↑↓→", "ехать") };
    let mut keys = vec![drive, ("Пробел", "огонь")];
    keys.extend(stop);
    keys.push(("F", "блок"));
    if teams {
        keys.push(("G", "метки"));
    }
    // На узком экране хвост не помещается: выход важнее прочего.
    let exit = ("Esc", "выйти");
    keys.extend(narrow.then_some(exit));
    keys.extend([("Q", "класс"), ("Z", "зум"), ("M", "карта")]);
    keys.extend((!narrow).then_some(exit));
    if app.report.is_some() {
        keys.push(("I", "итоги"));
    }
    keys.extend([("?", "помощь"), ("R", "реакции")]);
    if let Some(p) = &app.demo {
        let clock = |t: f64| format!("{}:{:02}", t as u32 / 60, t as u32 % 60);
        let state = match (p.ended(), p.paused) {
            (true, _) => "конец ".into(),
            (_, true) => "пауза ".into(),
            _ => format!("×{} ", p.speed),
        } + &format!("{} из {}", clock(p.time().min(p.length())), clock(p.length()));
        let play = if p.paused { "дальше" } else { "пауза" };
        let keys = [("Запись", state.as_str()), ("Пробел", play), ("Tab ←→", "другой танк")];
        let rest = [
            ("Esc", "выйти"),
            ("1 2 4", "скорость"),
            ("R", "сначала"),
            ("Z", "зум"),
            ("M", "карта"),
            ("I", "итоги"),
        ];
        hints(f, foot, &[&keys[..], &rest].concat());
    } else {
        hints(f, foot, &keys);
    }

    let Some(s) = &m.snap else {
        f.render_widget(Paragraph::new(paint("Загрузка…", DIM)).centered(), top);
        return;
    };
    top_bar(f, top, app, m, s);
    sidebar(f, right, app, m, s);
    overlay(f, field, app, s);
    if let Some(kind) = app.menu() {
        menu(f, field, kind);
    } else if let (Some(text), None) = (app.tips.text(), app.rejoin_left()) {
        tip(f, field, text);
    }
}

/// Открытый список: цифры и что они выбирают. На узком поле — столбиком.
fn menu(f: &mut Frame, field: Rect, kind: Menu) {
    let item = |(i, text): (usize, &&str)| {
        vec![
            Span::from(format!(" {} ", i + 1)).bold().fg(color(BG)).bg(color(ACCENT)),
            paint(format!(" {text}  "), TEXT),
        ]
    };
    let items = kind.items();
    let cells: Vec<Vec<Span>> = items.iter().enumerate().map(item).collect();
    let line = Line::from(cells.concat());
    let lines = match line.width() as u16 + 4 <= field.width {
        true => vec![line],
        false => cells.into_iter().map(Line::from).collect(),
    };
    let w = lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 3;
    let h = lines.len() as u16 + 2;
    if w > field.width || h > field.height {
        return;
    }
    let area = Rect { x: field.x + (field.width - w) / 2, y: field.bottom() - h, width: w, height: h };
    let (title, col) = match kind {
        Menu::Calls => ("Метка команде", CYAN),
        Menu::Reactions => ("Реакция", PINK),
    };
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(panel(title, col)), area);
}

/// Подсказка у нижнего края поля: не заслоняет танк, он в середине.
fn tip(f: &mut Frame, field: Rect, text: &str) {
    let len = text.chars().count() as u16;
    let w = (len + 4).min(field.width.saturating_sub(4));
    let h = if len + 4 <= w { 1 } else { 2 };
    if field.height < 12 {
        return;
    }
    let y = field.bottom() - h - 2;
    let area = Rect { x: field.x + (field.width - w) / 2, y, width: w, height: h };
    f.render_widget(Clear, area);
    let p = Paragraph::new(paint(text, ACCENT)).wrap(Wrap { trim: true }).centered();
    f.render_widget(p.bg(color(PANEL)), area);
}

fn top_bar(f: &mut Frame, area: Rect, app: &App, m: &Match, s: &Snapshot) {
    let mut spans =
        vec![Span::from(format!(" {} ", m.mode.title())).bold().fg(color(BG)).bg(color(mode_color(m.mode)))];
    // Состояние точек важнее названий: на узком экране оставляем его.
    let control = m.mode == Mode::Control;
    if control && area.width < 110 {
        spans.push(" ".into());
    } else {
        let map = m.map.as_ref().map_or("", |d| d.name.as_str());
        spans.push(paint(format!(" {} · {map}  ", m.name), DIM));
    }
    if m.mode.has_teams() {
        spans.push(Span::from(format!(" {} ", s.score[0])).bold().fg(Color::White).bg(color([190, 50, 50])));
        spans.push(paint(" : ", DIM));
        spans.push(Span::from(format!(" {} ", s.score[1])).bold().fg(Color::White).bg(color([50, 100, 210])));
        if control {
            spans.push(paint(format!(" до {}", control_goal(s.points.len())), DIM));
        }
        spans.push("  ".into());
    }
    if m.mode == Mode::Royale {
        spans.push(paint(format!("в живых: {}  ", s.alive), PINK).bold());
    }
    let time = format!("{}:{:02}  ", s.time_left / 60, s.time_left % 60);
    match s.phase {
        Phase::Waiting => spans.push(paint("разминка  ", ACCENT)),
        Phase::Playing if m.mode == Mode::Royale && s.time_left == 0 => {
            spans.push(paint("зона сомкнулась  ", RED).bold())
        }
        Phase::Playing => spans.push(paint(time, [255; 3]).bold()),
        _ => {}
    }
    // Куда ехать за флагами: стрелка и расстояние в клетках.
    for fl in &s.flags {
        let (dx, dy) = ((fl.x - s.you.cam_x) as i32, (fl.y - s.you.cam_y) as i32);
        let dist = (dx.abs() + dy.abs()) / TILE;
        let state = match (fl.carrier, fl.home) {
            (Some(c), _) if c == app.me => "у вас!".to_string(),
            (Some(_), _) => format!("унесён {} {dist}", arrow(dx, dy)),
            (None, true) => format!("{} {dist}", arrow(dx, dy)),
            (None, false) => format!("брошен {} {dist}", arrow(dx, dy)),
        };
        spans.push(paint(format!("⚑ {state}  "), team_color(fl.team)).bold());
    }
    if control {
        spans.extend(points::bar(s, arrow, area.width as usize >= 92 + 9 * s.points.len()));
    }
    spans.push(ping(app));
    f.render_widget(Line::from(spans), area);
}

fn arrow(dx: i32, dy: i32) -> &'static str {
    if dx == 0 && dy == 0 {
        return "•";
    }
    let sector = ((dy as f32).atan2(dx as f32) / std::f32::consts::FRAC_PI_4).round() as i32;
    ["→", "↘", "↓", "↙", "←", "↖", "↑", "↗"][sector.rem_euclid(8) as usize]
}

fn sidebar(f: &mut Frame, area: Rect, app: &App, m: &Match, s: &Snapshot) {
    // Место делим по важности: танк, мини-карта, игроки, события, реакции.
    let mut left = area.height.saturating_sub(6);
    let rows = match &m.map {
        Some(map) if app.profile.minimap && left >= 13 => {
            preview::rows(map, area.width - 2, (left - 8).min(16)) + 2
        }
        _ => 0,
    };
    left -= rows;
    let reactions = if left >= 24 { 4 } else { 0 };
    let events = if left >= 11 { (left * 2 / 5).min(12) } else { 0 };
    let [tank, mini, roster, react, feed] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Length(rows),
        Constraint::Min(3),
        Constraint::Length(reactions),
        Constraint::Length(events),
    ])
    .areas(area);
    if rows > 0 {
        let block = panel("Карта", GREEN);
        let inner = block.inner(mini);
        f.render_widget(block, mini);
        world::minimap(f.buffer_mut(), inner, m, app.me);
    }

    let y = &s.you;
    let mut hearts = vec![Span::from(" ")];
    for i in 0..y.class.stats().hp / UNIT {
        hearts.push(paint("♥ ", if i * UNIT < y.hp && y.alive { RED } else { [70, 60, 72] }).bold());
    }
    if y.shield {
        hearts.push(paint(" ◈ щит", CYAN).bold());
    }
    let brick = pickup_color(PickupKind::Supplies);
    hearts.push(paint(format!(" ▦{}", y.blocks), if y.blocks > 0 { brick } else { DIM }).bold());
    if let Some(s) = y.refill_s {
        hearts.push(paint(format!(" +{s}с"), DIM));
    }
    let mut class = vec![paint(format!(" {}", y.class.title()), TEXT).bold()];
    class.extend(gun(y));
    if y.next_class != y.class {
        class.push(paint(format!(" → {}", y.next_class.title()), DIM));
    }
    // Последние усиления: по два в строке.
    let mut effects = [vec![Span::from(" ")], vec![Span::from(" ")]];
    for (i, (kind, left)) in y.effects.iter().take(4).enumerate() {
        effects[i / 2].push(paint(format!("{} {left}  ", kind.title()), pickup_color(*kind)));
    }
    let [fx1, fx2] = effects;
    let col = player_color(app.me, y.team, app.me);
    let lines = vec![Line::from(class), Line::from(hearts), Line::from(fx1), Line::from(fx2)];
    f.render_widget(Paragraph::new(lines).block(panel(&app.name, col)), tank);

    let (ctf, control) = (m.mode == Mode::Ctf, m.mode == Mode::Control);
    // Рамка, значок, счёт и столбец режима с промежутками.
    let room = (roster.width as usize).saturating_sub(2 + 2 + 7 + if control { 6 } else { ctf as usize * 4 });
    let rows = m.roster.iter().map(|e| {
        let col = if e.alive && !e.away { player_color(e.id, e.team, app.me) } else { DIM };
        let mark = match (e.id == app.me, e.alive) {
            _ if e.away => "…",
            (true, _) => "▶",
            (_, false) => "✗",
            _ => match e.class {
                Class::Assault => "»",
                Class::Medium => "■",
                Class::Sniper => "◎",
                Class::Mechanic => "✚",
            },
        };
        // Когда тесно, имя важнее приписки «[BOT]».
        let short = e.name.split_once("] ").map_or(e.name.as_str(), |(_, n)| n);
        let name = if e.name.chars().count() > room { short } else { &e.name };
        let name = paint(format!("{mark} {name}"), col);
        let name = if e.id == app.me { name.bold() } else { name };
        let mut cells = vec![Line::from(name)];
        if ctf {
            cells.push(Line::from(paint(format!("⚑{}", e.captures), GREEN)));
        }
        if control {
            cells.push(Line::from(vec![
                paint(format!("●{}", e.captures), GREEN),
                paint(format!("+{}", e.assists), DIM),
            ]));
        }
        cells.push(Line::from(format!("{}/{}", e.kills, e.deaths)).alignment(Alignment::Right));
        Row::new(cells)
    });
    let mut widths = vec![Constraint::Min(8)];
    if ctf {
        widths.push(Constraint::Length(3));
    }
    if control {
        widths.push(Constraint::Length(5));
    }
    widths.push(Constraint::Length(6));
    f.render_widget(
        Table::new(rows, widths)
            .block(panel(if control { "Игроки  ●+пом. У/С" } else { "Игроки  У/С" }, ACCENT)),
        roster,
    );

    let react_line = |r: std::ops::Range<usize>| {
        let mut spans = vec![Span::from(" ")];
        for i in r {
            spans.push(paint(format!("{} ", i + 1), ACCENT));
            spans.push(Span::from(format!("{}  ", Reaction::ALL[i].emoji())));
        }
        Line::from(spans)
    };
    let lines = vec![react_line(0..3), react_line(3..6)];
    f.render_widget(Paragraph::new(lines).block(panel("Реакции: R и цифра", PINK)), react);

    let keep = feed.height.saturating_sub(2) as usize;
    let skip = m.feed.len().saturating_sub(keep);
    let lines: Vec<Line> = m.feed.iter().skip(skip).map(|e| feed_line(e, m, app.me)).collect();
    f.render_widget(Paragraph::new(lines).block(panel("События", CYAN)), feed);
}

/// Штурмовику — шкала нагрева, среднему — обойма.
fn gun(y: &You) -> Vec<Span<'static>> {
    let (all, left) = (y.class.stats().burst as usize, y.gun.left as usize);
    let left = left.min(all);
    if !y.alive || all < 2 {
        return vec![];
    }
    let mut bar = vec![Span::from(" ")];
    if y.class.cools() {
        let hot = all - left;
        let col = if y.gun.wait > 0 { RED } else { [255, 170 - 20 * hot.min(6) as u8, 60] };
        bar.push(paint("▰".repeat(hot), col).bold());
        bar.push(paint("▱".repeat(left), DIM));
    } else {
        bar.push(paint("▮".repeat(left), ACCENT).bold());
        bar.push(paint("▯".repeat(all - left), DIM));
    }
    if y.gun.wait > 0 {
        bar.push(paint(format!(" {}.{}с", y.gun.wait / 10, y.gun.wait % 10), RED).bold());
    }
    bar
}

fn feed_line(e: &FeedEvent, m: &Match, me: u32) -> Line<'static> {
    let who = |name: &String| {
        let name = clean_text(name, MAX_TITLE);
        let col = m.roster.iter().find(|r| r.name == name).map_or(TEXT, |r| player_color(r.id, r.team, me));
        paint(name, col).bold()
    };
    let point =
        |i: &u8, t: Team| paint(format!("● {}", points::letter(*i as usize)), points::team_color(t)).bold();
    let flag = |t: &Team| paint("⚑", team_color(*t)).bold();
    Line::from(match e {
        FeedEvent::RoundStart => vec![paint("— Бой начался! —", ACCENT).bold()],
        FeedEvent::Kill { killer: Some(k), victim } => {
            // Двум длинным именам с приписками иначе тесно.
            let tight = k.chars().count() + victim.chars().count() > 27;
            vec![who(k), paint(if tight { "➤" } else { " ➤ " }, RED), who(victim)]
        }
        FeedEvent::Kill { killer: None, victim } => vec![paint("зона ➤ ", RED), who(victim)],
        FeedEvent::FlagTaken { by, flag: t } => vec![who(by), paint(" взял ", DIM), flag(t)],
        FeedEvent::FlagDropped { flag: t } => vec![flag(t), paint(" брошен", DIM)],
        FeedEvent::FlagReturned { flag: t } => vec![flag(t), paint(" на базе", DIM)],
        FeedEvent::FlagCaptured { by, flag: t } => vec![who(by), paint(" захватил ", GREEN), flag(t)],
        FeedEvent::PointTaken { by, point: p, team } => {
            vec![who(by), paint(" взял ", GREEN), point(p, *team)]
        }
        FeedEvent::PointLost { point: p, team } => {
            let whose = if *team == Team::Red {
                " потеряна красными"
            } else {
                " потеряна синими"
            };
            vec![point(p, Team::Solo), paint(whose, DIM)]
        }
        FeedEvent::Joined(n) => vec![paint("+ ", GREEN), who(n)],
        FeedEvent::PauseVote { by, .. } => vec![who(by), paint(" просит паузу или её снять", DIM)],
        FeedEvent::Paused(n) => vec![who(n), paint(": пауза", DIM)],
        FeedEvent::Resumed(n) => vec![who(n), paint(": продолжаем", DIM)],
        FeedEvent::Lost(n) => vec![who(n), paint(" — нет связи", DIM)],
        FeedEvent::Back(n) => vec![who(n), paint(" снова в бою", GREEN)],
        FeedEvent::Left(n) => vec![paint("− ", RED), who(n)],
    })
}

fn overlay(f: &mut Frame, area: Rect, app: &App, s: &Snapshot) {
    let banner = |f: &mut Frame, text: String, col: Rgb| {
        let w = text.chars().count() as u16 + 6;
        let r = Rect { y: area.y + 1, height: 3.min(area.height), ..centered(area, w, 3) };
        f.render_widget(Clear, r);
        let p = Paragraph::new(paint(text, col).bold()).centered();
        f.render_widget(p.block(panel("", col)), r);
    };
    if let Some(left) = app.rejoin_left() {
        return banner(f, format!("Связь потеряна, возвращаемся в бой… {left} с   Esc — выйти"), RED);
    }
    match &s.phase {
        Phase::Waiting => banner(f, "Разминка: ждём второго игрока".into(), ACCENT),
        Phase::Countdown => banner(f, format!("Бой начнётся через {}", s.time_left), ACCENT),
        Phase::Playing if !s.you.alive => match s.you.respawn_s {
            Some(n) => banner(f, format!("Танк подбит! Возрождение через {n}"), RED),
            None => banner(f, "Вы выбыли — наблюдаете за боем".into(), PINK),
        },
        Phase::Playing => {
            let out = s.zone.is_some_and(|z| {
                let (x, y) = (s.you.cam_x, s.you.cam_y);
                x < z.x0 || x > z.x1 || y < z.y0 || y > z.y1
            });
            if out {
                banner(f, "Вернитесь в безопасную зону!".into(), RED);
            }
        }
        Phase::Finished(winner) => {
            if app.report.is_none() {
                let text = match winner {
                    Winner::Player(n) => format!("Победитель: {}", clean_text(n, MAX_TITLE)),
                    _ => "Бой окончен".into(),
                };
                banner(f, text, ACCENT);
            }
        }
    }
    let ended = matches!(s.phase, Phase::Finished(_));
    let film = app.demo.as_ref().is_some_and(|p| p.ended());
    if let (Some(r), true) = (&app.report, ended || film || app.show_report) {
        report::draw(f, area, r, &app.name, report_note(app, s, ended));
    }
}

/// Что можно сделать с итогами: последняя строка таблицы.
fn report_note(app: &App, s: &Snapshot, ended: bool) -> Line<'static> {
    let key = |k: &str| Span::from(format!(" {k} ")).bold().fg(color(BG)).bg(color(ACCENT));
    if app.demo.is_some() {
        return Line::from(vec![key("R"), paint(" сначала  ", DIM), key("I"), paint(" итоги", DIM)]);
    }
    let mut line = match &app.save {
        Save::None => vec![],
        Save::Offer(_, size) => {
            vec![key("K"), paint(format!(" скачать запись, {} КБ   ", size.div_ceil(1024)), TEXT)]
        }
        Save::Loading(d) => vec![paint(format!("Скачиваем запись: {}%   ", d.percent()), CYAN)],
        Save::Done => vec![paint("Запись сохранена: tanks --demo   ", GREEN)],
    };
    if ended {
        line.push(paint(format!("Новый раунд через {}", s.time_left), DIM));
    } else {
        line.extend([key("I"), paint(" закрыть", DIM)]);
    }
    line.into()
}

/// Для терминалов без TrueColor: ближайший цвет куба 6×6×6 или серой шкалы.
pub fn reduce_colors(buf: &mut Buffer) {
    let fix = |c: Color| match c {
        Color::Rgb(r, g, b) => {
            let near = |v: u8| {
                if v < 48 {
                    0
                } else if v < 115 {
                    1
                } else {
                    (v - 35) / 40
                }
            };
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            if hi - lo < 14 && (4..=242).contains(&hi) {
                Color::Indexed(232 + ((hi - 3) / 10).min(23))
            } else {
                Color::Indexed(16 + 36 * near(r) + 6 * near(g) + near(b))
            }
        }
        c => c,
    };
    for cell in &mut buf.content {
        cell.fg = fix(cell.fg);
        cell.bg = fix(cell.bg);
    }
}
