//! Соединение с сервером и поиск серверов в локальной сети.

use protocol::crypto::{connect, key_code, to_hex, Sealer};
use protocol::*;
use std::collections::BTreeMap;
use std::io::{self, BufReader};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

pub enum NetEvent {
    Msg(Box<ServerMsg>),
    Closed,
}

pub struct Conn {
    stream: TcpStream,
    sealer: Sealer,
    pub rx: Receiver<NetEvent>,
    /// Проверенный ключ сервера.
    pub server_key: String,
}

/// Добавляет порт по умолчанию, если он не указан.
pub fn normalize(address: &str) -> String {
    let a = address.trim();
    if a.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{a}]:{DEFAULT_PORT}")
    } else if a.ends_with(']') || !a.contains(':') {
        format!("{a}:{DEFAULT_PORT}")
    } else {
        a.to_string()
    }
}

/// Чем сервер должен подтвердить себя.
#[derive(Clone, Default)]
pub struct Expect {
    /// Ключ с прошлого раза.
    pub key: Option<String>,
    /// Код, который хозяин сервера сообщил сам: «адрес#код».
    pub code: Option<String>,
}

pub enum OpenError {
    Io(io::Error),
    /// Ключ не тот, что раньше: переустановка или подмена. Решает игрок.
    NewKey(String),
}

impl From<io::Error> for OpenError {
    fn from(e: io::Error) -> Self {
        OpenError::Io(e)
    }
}

/// Отделяет код сервера от адреса.
pub fn split_code(address: &str) -> (String, Option<String>) {
    match address.split_once('#') {
        Some((a, code)) => (normalize(a), Some(code.trim().to_uppercase())),
        None => (normalize(address), None),
    }
}

fn check(expect: &Expect, key: &[u8]) -> Result<(), OpenError> {
    let hex = to_hex(key);
    // Код от хозяина важнее памяти: он подтверждает и сменившийся ключ.
    if let Some(code) = &expect.code {
        if *code == key_code(key) {
            return Ok(());
        }
        let text = "код сервера не совпал: это другой сервер или в коде опечатка";
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, text).into());
    }
    match &expect.key {
        Some(known) if *known != hex => Err(OpenError::NewKey(hex)),
        _ => Ok(()),
    }
}

impl Conn {
    /// Соединяется и проверяет сервер. Ничего об игроке ещё не отправлено.
    pub fn open(address: &str, expect: &Expect) -> Result<Self, OpenError> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "адрес не найден");
        for addr in address.to_socket_addrs()? {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(4)) {
                Ok(s) => return Self::start(s, expect),
                Err(e) => last = e,
            }
        }
        Err(last.into())
    }

    /// То же, но не останавливая игру: ответ придёт в канал.
    pub fn open_later(address: String, expect: Expect) -> Receiver<Result<Self, OpenError>> {
        let (tx, rx) = channel();
        std::thread::spawn(move || tx.send(Self::open(&address, &expect)));
        rx
    }

    fn start(mut stream: TcpStream, expect: &Expect) -> Result<Self, OpenError> {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        // Сервер отвечает на Ping, поэтому долгая тишина — это обрыв связи.
        stream.set_read_timeout(Some(Duration::from_secs(6)))?;
        let (sealer, mut opener, key) = connect(&mut stream).map_err(|e| match e.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => io::Error::new(
                e.kind(),
                "защищённое соединение не удалось; возможно, у сервера старая версия",
            ),
            _ => e,
        })?;
        check(expect, &key)?;
        let (tx, rx) = channel();
        let mut reader = BufReader::new(stream.try_clone()?);
        std::thread::spawn(move || loop {
            let event = match opener.read(&mut reader) {
                Ok(m) => NetEvent::Msg(Box::new(m)),
                Err(_) => NetEvent::Closed,
            };
            let closed = matches!(event, NetEvent::Closed);
            if tx.send(event).is_err() || closed {
                return;
            }
        });
        Ok(Self { stream, sealer, rx, server_key: to_hex(&key) })
    }

    /// Ошибку записи сообщит читающий поток: сокет будет закрыт.
    pub fn send(&mut self, msg: &ClientMsg) {
        if self.sealer.write(&mut self.stream, msg).is_err() {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Широковещательный поиск серверов.
pub struct Finder {
    socket: Option<UdpSocket>,
    next_probe: Instant,
    found: BTreeMap<SocketAddr, (ServerAd, Instant)>,
}

impl Finder {
    pub fn new() -> Self {
        let socket = UdpSocket::bind("0.0.0.0:0")
            .ok()
            .filter(|s| s.set_broadcast(true).is_ok() && s.set_nonblocking(true).is_ok());
        Self { socket, next_probe: Instant::now(), found: BTreeMap::new() }
    }

    pub fn poll(&mut self) {
        let Some(s) = &self.socket else { return };
        let now = Instant::now();
        if now >= self.next_probe {
            self.next_probe = now + Duration::from_secs(2);
            for ip in [[255, 255, 255, 255], [127, 0, 0, 1]] {
                let _ = s.send_to(&probe_packet(), SocketAddr::from((ip, DEFAULT_PORT)));
            }
            self.found.retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(7));
        }
        let mut buf = [0u8; 256];
        for _ in 0..32 {
            let Ok((n, mut from)) = s.recv_from(&mut buf) else { break };
            if let Some(ad) = ServerAd::from_bytes(&buf[..n]) {
                from.set_port(ad.port);
                self.found.insert(from, (ad, now));
            }
        }
    }

    pub fn list(&self) -> Vec<(SocketAddr, &ServerAd)> {
        self.found.iter().map(|(a, (ad, _))| (*a, ad)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_must_prove_itself() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let known = Expect { key: Some(to_hex(&a)), code: None };
        assert!(check(&Expect::default(), &a).is_ok() && check(&known, &a).is_ok());
        assert!(matches!(check(&known, &b), Err(OpenError::NewKey(k)) if k == to_hex(&b)));
        // Код от хозяина сильнее памяти, но и сам обязан совпасть.
        let told = Expect { code: Some(key_code(&b)), ..known.clone() };
        assert!(check(&told, &b).is_ok());
        assert!(matches!(check(&told, &a), Err(OpenError::Io(_))));
        let (addr, code) = split_code(" host#abab-01 ");
        assert_eq!((addr.as_str(), code.as_deref()), ("host:7878", Some("ABAB-01")));
    }

    #[test]
    fn default_port() {
        assert_eq!(normalize(" host "), "host:7878");
        assert_eq!(normalize("1.2.3.4:5"), "1.2.3.4:5");
        assert_eq!(normalize("::1"), "[::1]:7878");
        assert_eq!(normalize("[::1]:9"), "[::1]:9");
    }
}
