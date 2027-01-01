use std::net::SocketAddr;
use std::process::exit;
use tanks_server::{Config, Server};

const HELP: &str = "\
Сервер игры «Танчики»

Использование: tanks-server [параметры]
  --bind АДРЕС:ПОРТ   где слушать (0.0.0.0:7878)
  --name ИМЯ          название сервера в списке локальной сети
  --data ПАПКА        где хранить игроков и рейтинг (data)
  --maps ПАПКА        карты *.txt; новые подхватываются на лету (maps)
  --bots N            дополнять общие комнаты ботами до N участников (8, 0 — выкл.)
  --skill УРОВЕНЬ     сложность ботов в общих комнатах: easy, normal, hard (normal)
  --max-players N     предел одновременных подключений (200)
  --no-discovery      не отвечать на поиск в локальной сети
  --no-update-check   не проверять новую версию на GitHub
  --check-map ФАЙЛ    проверить карту и выйти
  --version           показать версию";

fn check_map(path: &str) -> ! {
    let map = std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|text| protocol::MapData::parse(&text, "Без названия"));
    match map {
        Ok(m) => println!("«{}» {}×{}: всё верно", m.name, m.w, m.h),
        Err(e) => {
            eprintln!("Ошибка: {e}");
            exit(1);
        }
    }
    exit(0)
}

/// Настройки и нужно ли проверять обновления.
fn parse() -> Result<(Config, bool), String> {
    let mut cfg = Config::default();
    let mut updates = true;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a}: нужно значение"));
        let bad = |_| format!("{a}: неверное значение");
        match a.as_str() {
            "--bind" => cfg.bind = value()?.parse::<SocketAddr>().map_err(|_| bad(()))?,
            "--name" => cfg.name = protocol::clean_text(&value()?, 24),
            "--maps" => cfg.maps = value()?.into(),
            "--data" => cfg.data = value()?.into(),
            "--bots" => cfg.bots = value()?.parse::<u8>().map_err(|_| bad(()))?.min(protocol::MAX_FILL),
            "--skill" => cfg.skill = value()?.parse().map_err(|e| format!("{a}: {e}"))?,
            "--max-players" => cfg.max_players = value()?.parse().map_err(|_| bad(()))?,
            "--no-discovery" => cfg.discovery = false,
            "--check-map" => check_map(&value()?),
            "--no-update-check" => updates = false,
            "-V" | "--version" => {
                println!("tanks-server {}", update::CURRENT);
                exit(0);
            }
            "-h" | "--help" => {
                println!("{HELP}");
                exit(0);
            }
            _ => return Err(format!("Неизвестный параметр {a}\n\n{HELP}")),
        }
    }
    Ok((cfg, updates))
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() {
    let (cfg, updates) = parse().unwrap_or_else(|e| {
        eprintln!("{e}");
        exit(2);
    });
    let bind = cfg.bind;
    let result = async {
        let server = Server::bind(cfg).await?;
        println!("Сервер запущен на {}. Остановка — Ctrl+C.", server.local_addr()?);
        println!("Код сервера: {}", server.code());
        let addr = server.local_addr()?;
        let ip = match protocol::local_ip() {
            Some(ip) if addr.ip().is_unspecified() => ip.into(),
            _ => addr.ip(),
        };
        println!("Игрокам в вашей сети: tanks {}#{}", SocketAddr::new(ip, addr.port()), server.code());
        println!("Из браузера и с телефона: http://{}", SocketAddr::new(ip, addr.port()));
        if updates {
            std::thread::spawn(|| {
                if let Ok(v) = update::check().recv() {
                    println!("Есть новая версия {v} (у вас {}): {}", update::CURRENT, update::PAGE);
                }
            });
        }
        server.run(stop_signal()).await
    };
    if let Err(e) = result.await {
        eprintln!("Ошибка сервера ({bind}): {e}");
        exit(1);
    }
    println!("Данные сохранены, сервер остановлен.");
}
