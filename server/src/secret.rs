//! Постоянный ключ сервера: по нему клиенты узнают, что сервер тот же самый.

use protocol::crypto::{from_hex, to_hex, ServerKey};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Читает ключ, а при первом запуске создаёт. Испорченный файл — ошибка:
/// молча сменить ключ значило бы напугать всех игроков подменой сервера.
pub fn load(path: &Path) -> io::Result<ServerKey> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text).ok_or_else(|| {
            let text = format!("файл ключа {} испорчен; восстановите его из копии", path.display());
            io::Error::new(io::ErrorKind::InvalidData, text)
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => create(path),
        Err(e) => Err(e),
    }
}

fn parse(text: &str) -> Option<ServerKey> {
    let mut keys = text.lines().map(|l| from_hex(l.trim()).filter(|k| k.len() == 32));
    Some(ServerKey { private: keys.next()??, public: keys.next()?? })
}

fn create(path: &Path) -> io::Result<ServerKey> {
    let key = ServerKey::generate()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(path)?;
    f.write_all(format!("{}\n{}\n", to_hex(&key.private), to_hex(&key.public)).as_bytes())?;
    f.sync_all()?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_survives_restart_and_damage_is_reported() {
        let dir = std::env::temp_dir().join(format!("tanks-key-{}", std::process::id()));
        let path = dir.join("server.key");
        let first = load(&path).unwrap();
        assert_eq!(load(&path).unwrap().private, first.private);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::write(&path, "abc").unwrap();
        assert!(load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
