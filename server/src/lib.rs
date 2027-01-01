mod conn;
mod game;
#[cfg(feature = "gym")]
pub use game::{gym, neural};
mod hub;
mod map;
mod net;
mod record;
mod room;
mod secret;
mod store;
mod web;

use protocol::{is_probe, Mode, ServerAd, Skill, DEFAULT_PORT, SEARCH_PORTS};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, UdpSocket};

pub struct Config {
    pub bind: SocketAddr,
    pub name: String,
    pub data: PathBuf,
    /// Папка с картами `*.txt`.
    pub maps: PathBuf,
    pub max_players: usize,
    pub discovery: bool,
    /// До скольких участников дополнять стандартные комнаты ботами.
    pub bots: u8,
    pub skill: Skill,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: ([0, 0, 0, 0], DEFAULT_PORT).into(),
            name: "Танчики".into(),
            data: "data".into(),
            maps: protocol::maps_dir(),
            max_players: 200,
            discovery: true,
            bots: 8,
            skill: Skill::Normal,
        }
    }
}

pub struct Server {
    listener: TcpListener,
    hub: Arc<hub::Hub>,
    discovery: bool,
    maps: PathBuf,
    map_errors: Vec<String>,
}

impl Server {
    pub async fn bind(cfg: Config) -> io::Result<Self> {
        let store = store::Store::open(cfg.data.join("players.json"))?;
        let key = secret::load(&cfg.data.join("server.key"))?;
        let listener = TcpListener::bind(cfg.bind).await?;
        let hub = hub::Hub::new(cfg.name, key, cfg.max_players, store);
        let mut map_errors = vec![];
        reload_maps(&hub, &cfg.maps, &mut map_errors);
        for mode in Mode::ALL {
            hub.create_room(room::Setup {
                name: "Общий бой".into(),
                mode,
                bots: protocol::Bots::Fill { count: cfg.bots, skill: cfg.skill },
                source: game::MapSource::Rotation(hub.maps.clone()),
                permanent: true,
                rated: true,
                // Чужие люди не должны останавливать друг другу игру.
                rules: protocol::Rules { pauses: false, ..protocol::Rules::usual(mode) },
            })
            .map_err(io::Error::other)?;
        }
        Ok(Self { listener, hub, discovery: cfg.discovery, maps: cfg.maps, map_errors })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Код, по которому игроки могут убедиться, что сервер настоящий.
    pub fn code(&self) -> String {
        protocol::crypto::key_code(&self.hub.key.public)
    }

    /// Работает до завершения `stop`, затем сохраняет данные.
    pub async fn run(self, stop: impl std::future::Future<Output = ()>) -> io::Result<()> {
        let addr = self.local_addr()?;
        if self.discovery {
            tokio::spawn(discovery(self.hub.clone(), addr));
        }
        let mut save = tokio::time::interval(Duration::from_secs(10));
        // Новые и исправленные карты подхватываются без перезапуска.
        let (hub, dir, mut errors) = (self.hub.clone(), self.maps.clone(), self.map_errors);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            reload_maps(&hub, &dir, &mut errors);
        });
        tokio::pin!(stop);
        loop {
            tokio::select! {
                _ = &mut stop => return self.hub.store.save(),
                _ = save.tick() => {
                    let hub = self.hub.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Err(e) = hub.store.save() {
                            eprintln!("Не удалось сохранить игроков: {e}");
                        }
                    });
                }
                conn = self.listener.accept() => match conn {
                    Ok((stream, peer)) => {
                        tokio::spawn(conn::serve(self.hub.clone(), stream, peer.ip()));
                    }
                    Err(e) => {
                        eprintln!("accept: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
            }
        }
    }
}

fn reload_maps(hub: &hub::Hub, dir: &std::path::Path, known_errors: &mut Vec<String>) {
    let (maps, errors) = protocol::load_dir(dir);
    for e in errors.iter().filter(|e| !known_errors.contains(e)) {
        eprintln!("Карта не загружена: {e}");
    }
    *known_errors = errors;
    let mut pool = hub.maps.write().unwrap();
    if *pool != maps {
        println!("Карт в папке {}: {}", dir.display(), maps.len());
        *pool = maps;
    }
}

/// Отвечает на широковещательные запросы клиентов в локальной сети.
/// Порт поиска не зависит от игрового, иначе клиент не знал бы, куда спрашивать.
async fn discovery(hub: Arc<hub::Hub>, addr: SocketAddr) {
    // Не на адресе карты: на нём широковещательные запросы не слышны.
    let ip = if addr.ip().is_loopback() { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
    let mut socket = None;
    for port in SEARCH_PORTS {
        if let Ok(s) = UdpSocket::bind((ip, port)).await {
            socket = Some(s);
            break;
        }
    }
    let Some(socket) = socket else {
        return eprintln!("Поиск по локальной сети недоступен: порты UDP {SEARCH_PORTS:?} заняты");
    };
    let mut buf = [0u8; 256];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((n, from)) if is_probe(&buf[..n]) => {
                let ad = ServerAd::new(&hub.name, addr.port(), hub.online() as u16);
                if let Ok(b) = ad.to_bytes() {
                    let _ = socket.send_to(&b, from).await;
                }
            }
            Ok(_) => {}
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}
