//! Игра из браузера. На том же порту сервер отдаёт страницу, а соединение
//! WebSocket превращает в обычный поток байтов: внутри те же шифрованные
//! кадры, что и у игры в терминале, и те же проверки.

use flate2::{write::GzEncoder, Compression};
use futures_util::{SinkExt, StreamExt};
use std::io::{self, Write};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Message, Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

/// Так начинается запрос `GET`. Игра начинает с длины кадра — других байтов.
pub const START: &[u8; 2] = b"GE";
const MAX_HEAD: usize = 8 * 1024;
const WAIT: Duration = Duration::from_secs(5);
/// Мобильная сеть бывает медленной, а файлы не мгновенны.
const SEND_WAIT: Duration = Duration::from_secs(60);
const PIPE: usize = 64 * 1024;

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut z = GzEncoder::new(vec![], Compression::best());
    z.write_all(data).and_then(|_| z.finish()).expect("сжатие в память")
}

/// Файлы страницы: путь, вид и сжатое содержимое.
static FILES: LazyLock<Vec<(&str, &str, Vec<u8>)>> = LazyLock::new(|| {
    macro_rules! file {
        ($path:expr, $name:expr, $kind:expr) => {
            ($path, $kind, gzip(include_bytes!(concat!("../../web/page/", $name))))
        };
    }
    vec![
        file!("/", "index.html", "text/html; charset=utf-8"),
        file!("/style.css", "style.css", "text/css; charset=utf-8"),
        file!("/game.js", "game.js", "text/javascript; charset=utf-8"),
        file!("/draw.js", "draw.js", "text/javascript; charset=utf-8"),
        file!("/core.wasm", "core.wasm", "application/wasm"),
        file!("/icon.svg", "icon.svg", "image/svg+xml"),
        file!("/app.webmanifest", "app.webmanifest", "application/manifest+json"),
    ]
});

/// Только свои файлы и соединения; в чужую страницу игру не встроить.
const GUARD: &str = "Content-Security-Policy: default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
style-src 'self' 'unsafe-inline'; img-src 'self' data:; manifest-src 'self'; connect-src 'self' ws: wss:; \
base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n";

struct Head {
    path: String,
    fields: Vec<(String, String)>,
}

impl Head {
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.split("\r\n");
        let mut first = lines.next()?.split(' ');
        if first.next()? != "GET" {
            return None;
        }
        let path = first.next()?.split(['?', '#']).next()?.to_string();
        let field = |l: &str| l.split_once(':').map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()));
        Some(Self { path, fields: lines.filter_map(field).collect() })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Ключ, если это просьба открыть WebSocket с нашей же страницы.
    fn socket(&self) -> Option<&str> {
        let upgrade = self.get("upgrade")?.eq_ignore_ascii_case("websocket");
        // Чужой сайт не должен играть от имени зашедшего на него.
        let own = match (self.get("origin"), self.get("host")) {
            (Some(o), Some(h)) => o.split_once("://").is_some_and(|(_, o)| o.eq_ignore_ascii_case(h)),
            (None, _) => true,
            _ => false,
        };
        let version = self.get("sec-websocket-version") == Some("13");
        self.get("sec-websocket-key").filter(|_| upgrade && own && version)
    }
}

/// Дочитывает заголовок по байту-другому не больше `MAX_HEAD`.
async fn read_head(s: &mut TcpStream) -> io::Result<Option<Head>> {
    let mut buf = START.to_vec();
    while !buf.ends_with(b"\r\n\r\n") {
        // После заголовка клиент ждёт ответа, так что лишнего не прочтём.
        if buf.len() >= MAX_HEAD || s.read_buf(&mut buf).await? == 0 {
            return Ok(None);
        }
    }
    Ok(std::str::from_utf8(&buf).ok().and_then(Head::parse))
}

async fn reply(s: &mut TcpStream, status: &str, kind: &str, body: &[u8], packed: bool) -> io::Result<()> {
    let encoding = if packed { "Content-Encoding: gzip\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{encoding}{GUARD}\
         Cache-Control: no-cache\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).await?;
    s.write_all(body).await?;
    s.shutdown().await
}

/// Отвечает браузеру. Если он пришёл играть, возвращает поток байтов игры.
pub async fn answer(mut s: TcpStream) -> Option<DuplexStream> {
    let head = timeout(WAIT, read_head(&mut s)).await.ok()?.ok()?;
    let text = "text/plain; charset=utf-8";
    let Some(head) = head else {
        let _ = timeout(WAIT, reply(&mut s, "400 Bad Request", text, "Непонятный запрос".as_bytes(), false))
            .await;
        return None;
    };
    if head.path != "/play" {
        let sent = match FILES.iter().find(|f| f.0 == head.path) {
            Some((_, kind, body)) => timeout(SEND_WAIT, reply(&mut s, "200 OK", kind, body, true)).await,
            None => {
                timeout(WAIT, reply(&mut s, "404 Not Found", text, "Такой страницы нет".as_bytes(), false))
                    .await
            }
        };
        let _ = sent;
        return None;
    }
    let Some(key) = head.socket() else {
        let _ =
            timeout(WAIT, reply(&mut s, "403 Forbidden", text, "Сюда подключается игра".as_bytes(), false))
                .await;
        return None;
    };
    let hello = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\r\n",
        derive_accept_key(key.as_bytes())
    );
    timeout(WAIT, s.write_all(hello.as_bytes())).await.ok()?.ok()?;
    let (ours, theirs) = tokio::io::duplex(PIPE);
    tokio::spawn(bridge(s, theirs));
    Some(ours)
}

/// Перекладывает байты между WebSocket и сервером, пока живы обе стороны.
async fn bridge(s: TcpStream, mut pipe: DuplexStream) {
    let limits = WebSocketConfig::default().max_message_size(Some(PIPE)).max_frame_size(Some(PIPE));
    let mut ws = WebSocketStream::from_raw_socket(s, Role::Server, Some(limits)).await;
    let mut out = Vec::with_capacity(PIPE);
    loop {
        tokio::select! {
            msg = ws.next() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    if !matches!(timeout(WAIT, pipe.write_all(&b)).await, Ok(Ok(()))) {
                        return;
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return,
            },
            n = pipe.read_buf(&mut out) => {
                if !matches!(n, Ok(1..)) {
                    let _ = timeout(WAIT, ws.close(None)).await;
                    return;
                }
                let b = std::mem::replace(&mut out, Vec::with_capacity(PIPE));
                if !matches!(timeout(WAIT, ws.send(Message::Binary(b.into()))).await, Ok(Ok(()))) {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_page_may_open_a_socket() {
        let head = |origin: &str| {
            let text = format!(
                "GET /play?x HTTP/1.1\r\nHost: 10.0.0.5:7878\r\nUpgrade: WebSocket\r\n{origin}\
                 Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: abc\r\n\r\n"
            );
            Head::parse(&text).unwrap()
        };
        assert_eq!(head("").path, "/play");
        assert_eq!(head("Origin: http://10.0.0.5:7878\r\n").socket(), Some("abc"));
        assert_eq!(head("Origin: https://10.0.0.5:7878\r\n").socket(), Some("abc"));
        assert_eq!(head("Origin: http://evil.example\r\n").socket(), None);
        assert_eq!(head("Origin: null\r\n").socket(), None);
        assert!(Head::parse("POST / HTTP/1.1\r\n\r\n").is_none() && Head::parse("").is_none());
    }
}
