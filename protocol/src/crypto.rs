//! Шифрование соединения: Noise NX (X25519, ChaCha20-Poly1305, BLAKE2s).
//!
//! Сервер подтверждает себя постоянным ключом, клиент запоминает его при первом
//! входе. На каждое соединение вырабатываются свежие ключи, поэтому записанный
//! трафик не расшифровать, даже если позже украсть ключ сервера.
//!
//! Кадры нумеруются с обеих сторон: повторённый, переставленный или изменённый
//! кадр не расшифруется, и соединение закроется.

use crate::{bad_data, decode, encode};
use serde::{de::DeserializeOwned, Serialize};
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::io::{self, Read, Write};
use std::sync::Arc;

const PATTERN: &str = "Noise_NX_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"tanks";
/// На столько байт шифрованный кадр длиннее исходного.
pub const OVERHEAD: usize = 16;
/// Длина первого сообщения клиента.
pub const FIRST_LEN: usize = 32;
/// Больше ответ сервера при рукопожатии не бывает.
const REPLY_MAX: usize = 256;

/// Постоянный ключ сервера.
pub struct ServerKey {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

fn builder() -> io::Result<Builder<'static>> {
    Builder::new(PATTERN.parse().map_err(bad_data)?).prologue(PROLOGUE).map_err(bad_data)
}

impl ServerKey {
    pub fn generate() -> io::Result<Self> {
        let k = builder()?.generate_keypair().map_err(bad_data)?;
        Ok(Self { private: k.private, public: k.public })
    }
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let ok = s.len() % 2 == 0 && s.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect())
}

/// Короткий код ключа: его можно сверить по телефону. 80 бит — подобрать
/// другой ключ с таким же кодом не получится.
pub fn key_code(public: &[u8]) -> String {
    let hex = to_hex(&public[..public.len().min(10)]).to_uppercase();
    hex.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-")
}

/// Шифрует исходящие кадры.
pub struct Sealer {
    state: Arc<StatelessTransportState>,
    count: u64,
}

/// Расшифровывает входящие.
pub struct Opener {
    state: Arc<StatelessTransportState>,
    count: u64,
}

fn split(hs: HandshakeState) -> io::Result<(Sealer, Opener)> {
    let state = Arc::new(hs.into_stateless_transport_mode().map_err(bad_data)?);
    Ok((Sealer { state: state.clone(), count: 0 }, Opener { state, count: 0 }))
}

impl Sealer {
    /// Тело кадра → готовый к отправке кадр с длиной.
    pub fn seal(&mut self, body: &[u8]) -> io::Result<Vec<u8>> {
        let len = body.len() + OVERHEAD;
        let mut out = vec![0; 2 + len];
        out[..2].copy_from_slice(&u16::try_from(len).map_err(bad_data)?.to_le_bytes());
        self.state.write_message(self.count, body, &mut out[2..]).map_err(bad_data)?;
        self.count += 1;
        Ok(out)
    }

    pub fn write<T: Serialize>(&mut self, w: &mut impl Write, msg: &T) -> io::Result<()> {
        let frame = self.seal(&encode(msg)?[2..])?;
        w.write_all(&frame)
    }
}

impl Opener {
    pub fn open(&mut self, body: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = vec![0; body.len()];
        let n = self.state.read_message(self.count, body, &mut out).map_err(bad_data)?;
        self.count += 1;
        out.truncate(n);
        Ok(out)
    }

    pub fn read<T: DeserializeOwned>(&mut self, r: &mut impl Read) -> io::Result<T> {
        let body = read_frame(r, u16::MAX as usize)?;
        decode(&self.open(&body)?)
    }
}

fn read_frame(r: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    r.read_exact(&mut len)?;
    let len = u16::from_le_bytes(len) as usize;
    if len > max {
        return Err(bad_data("слишком большой кадр"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok(body)
}

fn frame(body: &[u8]) -> Vec<u8> {
    [&(body.len() as u16).to_le_bytes()[..], body].concat()
}

/// Рукопожатие со стороны клиента. Возвращает и ключ сервера: доверять ли
/// ему, решает вызывающий — до отправки чего-либо секретного.
pub fn connect(stream: &mut (impl Read + Write)) -> io::Result<(Sealer, Opener, Vec<u8>)> {
    let (greeting, first) = Greeting::new()?;
    stream.write_all(&first)?;
    greeting.finish(&read_frame(stream, REPLY_MAX)?)
}

/// То же по шагам: в браузере ждать ответа нельзя.
pub struct Greeting(HandshakeState);

impl Greeting {
    /// И первый кадр для сервера.
    pub fn new() -> io::Result<(Self, Vec<u8>)> {
        let mut hs = builder()?.build_initiator().map_err(bad_data)?;
        let mut buf = [0u8; REPLY_MAX];
        let n = hs.write_message(&[], &mut buf).map_err(bad_data)?;
        Ok((Self(hs), frame(&buf[..n])))
    }

    /// `reply` — тело ответного кадра.
    pub fn finish(mut self, reply: &[u8]) -> io::Result<(Sealer, Opener, Vec<u8>)> {
        let mut buf = [0u8; REPLY_MAX];
        self.0.read_message(reply, &mut buf).map_err(bad_data)?;
        let key = self.0.get_remote_static().ok_or_else(|| bad_data("сервер не показал ключ"))?.to_vec();
        let (sealer, opener) = split(self.0)?;
        Ok((sealer, opener, key))
    }
}

/// Рукопожатие со стороны сервера: первое сообщение клиента → ответный кадр.
pub fn accept(key: &ServerKey, first: &[u8]) -> io::Result<(Vec<u8>, Sealer, Opener)> {
    let b = builder()?.local_private_key(&key.private).map_err(bad_data)?;
    let mut hs = b.build_responder().map_err(bad_data)?;
    let mut buf = [0u8; REPLY_MAX];
    hs.read_message(first, &mut buf).map_err(bad_data)?;
    let n = hs.write_message(&[], &mut buf).map_err(bad_data)?;
    let reply = frame(&buf[..n]);
    let (sealer, opener) = split(hs)?;
    Ok((reply, sealer, opener))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Поток, где «сервер» отвечает сразу внутри `write`.
    struct Loop<'a> {
        key: &'a ServerKey,
        reply: Vec<u8>,
        server: Option<(Sealer, Opener)>,
    }
    impl Write for Loop<'_> {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            assert_eq!(b.len(), 2 + FIRST_LEN);
            let (reply, s, o) = accept(self.key, &b[2..])?;
            (self.reply, self.server) = (reply, Some((s, o)));
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Read for Loop<'_> {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            let n = b.len().min(self.reply.len());
            b[..n].copy_from_slice(&self.reply[..n]);
            self.reply.drain(..n);
            Ok(n)
        }
    }

    fn pair(key: &ServerKey) -> (Sealer, Opener, Sealer, Opener) {
        let mut l = Loop { key, reply: vec![], server: None };
        let (cs, co, shown) = connect(&mut l).unwrap();
        assert_eq!(shown, key.public);
        let (ss, so) = l.server.unwrap();
        (cs, co, ss, so)
    }

    #[test]
    fn both_sides_understand_each_other_and_nobody_else() {
        let key = ServerKey::generate().unwrap();
        let (mut cs, mut co, mut ss, mut so) = pair(&key);
        for text in [&b"secret token"[..], b"", &[7; 60_000]] {
            let f = cs.seal(text).unwrap();
            assert!(text.is_empty() || !f.windows(text.len()).any(|w| w == text));
            assert_eq!(so.open(&f[2..]).unwrap(), text);
            assert_eq!(co.open(&ss.seal(text).unwrap()[2..]).unwrap(), text);
        }
        // Другое соединение с тем же сервером — другие ключи.
        let (mut other, ..) = pair(&key);
        let (.., mut fresh) = pair(&key);
        assert!(fresh.open(&other.seal(b"x").unwrap()[2..]).is_err());
    }

    #[test]
    fn changed_repeated_and_reordered_frames_are_rejected() {
        let key = ServerKey::generate().unwrap();
        let (mut cs, _, _, mut so) = pair(&key);
        let (a, b) = (cs.seal(b"one").unwrap(), cs.seal(b"two").unwrap());
        assert!(so.open(&b[2..]).is_err(), "второй раньше первого");
        let mut bad = a.clone();
        bad[5] ^= 1;
        assert!(so.open(&bad[2..]).is_err());
        assert_eq!(so.open(&a[2..]).unwrap(), b"one");
        assert!(so.open(&a[2..]).is_err(), "повтор");
        assert_eq!(so.open(&b[2..]).unwrap(), b"two");
        assert!(so.open(&[]).is_err() && so.open(&[1; 5]).is_err());
    }

    #[test]
    fn key_text_forms() {
        let key = ServerKey::generate().unwrap();
        assert_eq!(from_hex(&to_hex(&key.public)).unwrap(), key.public);
        assert!(from_hex("abc").is_none() && from_hex("zz").is_none() && from_hex("ёё").is_none());
        assert_eq!(key_code(&[0xAB; 32]), "ABAB-ABAB-ABAB-ABAB-ABAB");
    }
}
