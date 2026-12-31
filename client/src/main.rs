mod app;
mod controls;
mod crew;
mod demo;
mod dots;
mod fog;
mod gfx;
mod help;
mod net;
mod points;
mod preview;
mod profile;
mod report;
mod smooth;
mod solo;
mod term;
mod tiles;
mod tips;
mod trail;
mod ui;
mod world;

use app::App;
use ratatui::crossterm::event::{
    self, DisableFocusChange, EnableFocusChange, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::terminal::{
    supports_keyboard_enhancement, BeginSynchronizedUpdate, EndSynchronizedUpdate,
};
use ratatui::crossterm::{execute, queue};
use ratatui::prelude::{CrosstermBackend, Terminal};
use std::io::{self, stdout, Stdout};
use std::time::{Duration, Instant};

const HELP: &str = "\
Танчики — сетевая аркада в терминале

Использование: tanks [адрес[:порт][#код сервера]] [--name ИМЯ]
               tanks --solo [--skill easy|normal|hard|neuro]
                                 игра с ботами без отдельного сервера
               tanks --demo [ФАЙЛ]
                                 запись боя; без имени — последняя скачанная
               --plain-graphics  крупные точки, если вместо картинки видны квадратики
               --no-update-check не проверять новую версию на GitHub
               --version         показать версию

Без параметров открывается экран входа с поиском серверов в локальной сети.";

const FRAME: Duration = Duration::from_millis(16);

fn main() -> io::Result<()> {
    let mut profile = profile::Profile::load();
    let mut auto = false;
    let mut want_solo = false;
    let mut updates = true;
    let mut fine = dots::supported();
    let mut player = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("tanks {}", update::CURRENT);
                return Ok(());
            }
            "--no-update-check" => updates = false,
            "--plain-graphics" => fine = false,
            "--name" => profile.name = args.next().unwrap_or_default(),
            "--solo" => want_solo = true,
            "--demo" => {
                // Без имени файла — последняя скачанная.
                let path = args.next().map_or_else(demo::latest, |p| Ok(p.into()));
                match path.and_then(|p| demo::Player::open(&p)) {
                    Ok(p) => player = Some(p),
                    Err(e) => {
                        eprintln!("Не удалось открыть запись: {e}");
                        std::process::exit(2);
                    }
                }
            }
            "--skill" => match args.next().unwrap_or_default().parse() {
                Ok(s) => profile.skill = s,
                Err(e) => {
                    eprintln!("--skill: {e}");
                    std::process::exit(2);
                }
            },
            _ if a.starts_with('-') => {
                eprintln!("Неизвестный параметр {a}\n\n{HELP}");
                std::process::exit(2);
            }
            _ => {
                profile.address = a;
                auto = true;
            }
        }
    }

    // Живёт до конца main: при выходе локальный сервер останавливается.
    let mut _solo = None;
    if want_solo {
        let s = solo::start(profile.skill).unwrap_or_else(|e| {
            eprintln!("Не удалось запустить локальный сервер: {e}");
            std::process::exit(1);
        });
        if profile.name.is_empty() {
            profile.name = "Игрок".into();
        }
        profile.address = s.address();
        auto = true;
        _solo = Some(s);
    }

    drop(ratatui::init()); // готовит терминал; рисуем через свой вывод
    let mut terminal =
        Terminal::new(term::Lean(CrosstermBackend::new(stdout()))).inspect_err(|_| ratatui::restore())?;
    let enhanced = supports_keyboard_enhancement().unwrap_or(false);
    // Windows сообщает об отпускании клавиш всегда.
    let releases = enhanced || cfg!(windows);
    let _ = execute!(stdout(), EnableFocusChange);
    if enhanced {
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;
        let _ = execute!(stdout(), PushKeyboardEnhancementFlags(flags));
    }
    let mut app = App::new(profile, releases);
    app.gfx.fine = fine;
    app.updates = updates.then(update::check);
    if auto && protocol::valid_name(&app.profile.name) {
        app.connecting = Some(app.profile.address.clone());
    }
    if let Some(p) = player {
        app.watch(p);
    }
    let result = run(&mut terminal, &mut app);
    if enhanced {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), DisableFocusChange);
    ratatui::restore();
    app.goodbye();
    let _ = app.profile.save(); // запоминаем выбранный класс
    result
}

fn run(terminal: &mut Terminal<term::Lean<Stdout>>, app: &mut App) -> io::Result<()> {
    // Консоль Windows 10 и новее показывает все цвета, но не говорит об этом.
    app.truecolor =
        cfg!(windows) || std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit");
    let mut next_frame = Instant::now();
    while !app.quit {
        app.update();
        if Instant::now() >= next_frame {
            next_frame = Instant::now() + FRAME;
            // Кадр появляется целиком: терминал не покажет его наполовину.
            let _ = queue!(stdout(), BeginSynchronizedUpdate);
            terminal.draw(|f| {
                ui::draw(f, app);
                if !app.truecolor {
                    ui::reduce_colors(f.buffer_mut());
                }
            })?;
            let _ = execute!(stdout(), EndSynchronizedUpdate);
            if app.connecting.is_some() {
                app.connect_now();
            }
        }
        if event::poll(Duration::from_millis(8))? {
            app.on_event(event::read()?);
            while event::poll(Duration::ZERO)? {
                app.on_event(event::read()?);
            }
        }
    }
    Ok(())
}
