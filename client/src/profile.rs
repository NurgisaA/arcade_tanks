//! Локальный профиль: последнее имя, адрес и токены аккаунтов.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::{env, fs, io};

/// Масштаб камеры.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
pub enum Zoom {
    // Самый мелкий масштаб отключён. Вернуть: раскомментировать здесь, в `next`
    // и в `ui::game`, убрать `alias`.
    // Far,
    #[default]
    #[serde(alias = "Far")] // иначе старый профиль не прочитается и пропадут токены
    Near,
    /// Подробная картинка, размер — по окну.
    Big,
}

impl Zoom {
    pub fn next(self) -> Self {
        match self {
            // Zoom::Far => Zoom::Near,
            Zoom::Near => Zoom::Big,
            Zoom::Big => Zoom::Near, // Zoom::Far,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub address: String,
    pub class: protocol::Class,
    /// За какую команду заходить; `Solo` — за любую.
    pub team: protocol::Team,
    pub zoom: Zoom,
    /// Свой состав ботов для новых комнат.
    pub crew: Vec<protocol::BotSpec>,
    pub minimap: bool,
    pub tips_off: bool,
    /// Прочитанные подсказки.
    pub tips_seen: BTreeSet<String>,
    /// Последняя выбранная сложность ботов.
    pub skill: protocol::Skill,
    /// Ключ — «ключ сервера|имя»: токен одного сервера никогда не уходит
    /// другому, даже по тому же адресу. Старые записи — «адрес|имя».
    tokens: BTreeMap<String, String>,
    /// Известные серверы: адрес → ключ.
    servers: BTreeMap<String, String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            address: String::new(),
            class: Default::default(),
            team: Default::default(),
            zoom: Zoom::default(),
            crew: vec![],
            minimap: true,
            tips_off: false,
            tips_seen: BTreeSet::new(),
            skill: Default::default(),
            tokens: BTreeMap::new(),
            servers: BTreeMap::new(),
        }
    }
}

/// Папка настроек игры.
pub fn dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .or_else(|| env::var_os("APPDATA"))
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("tanks"))
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("profile.json"))
}

fn key(server: &str, name: &str) -> String {
    format!("{server}|{}", name.to_lowercase())
}

impl Profile {
    pub fn load() -> Self {
        path()
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Ключ, который был у сервера по этому адресу в прошлый раз.
    pub fn server_key(&self, address: &str) -> Option<&str> {
        self.servers.get(address).map(String::as_str)
    }

    pub fn trust(&mut self, address: &str, server: &str) {
        self.servers.insert(address.into(), server.into());
    }

    /// Токен для сервера с ключом `server`. Запись прежнего вида годится, только
    /// пока ключ по этому адресу неизвестен.
    pub fn token(&self, address: &str, server: &str, name: &str) -> Option<String> {
        let old = || self.tokens.get(&key(address, name)).filter(|_| self.server_key(address).is_none());
        self.tokens.get(&key(server, name)).or_else(old).cloned()
    }

    /// Вход удался: запоминаем сервер и токен, старую запись переносим.
    pub fn logged_in(&mut self, address: &str, server: &str, name: &str, token: Option<String>) {
        if let Some(t) = token.or_else(|| self.token(address, server, name)) {
            self.tokens.insert(key(server, name), t);
            self.tokens.remove(&key(address, name));
        }
        self.trust(address, server);
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = path() else { return Ok(()) };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        serde_json::to_writer_pretty(opts.open(&tmp)?, self)?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_belong_to_the_server_key() {
        let mut p = Profile::default();
        p.tokens.insert(key("host:1", "Ann"), "old".into());
        assert_eq!(p.token("host:1", "AA", "ann").as_deref(), Some("old"));
        p.logged_in("host:1", "AA", "Ann", None);
        // Тот же сервер по другому адресу — узнаём; чужой по тому же — нет.
        assert_eq!(p.token("host:2", "AA", "Ann").as_deref(), Some("old"));
        assert_eq!(p.token("host:1", "BB", "Ann"), None);
        p.trust("host:1", "BB");
        assert_eq!(p.token("host:1", "BB", "Ann"), None);
        p.logged_in("host:1", "BB", "Ann", Some("new".into()));
        assert_eq!(p.token("host:1", "BB", "Ann").as_deref(), Some("new"));
        assert_eq!(p.token("host:2", "AA", "Ann").as_deref(), Some("old"));
    }
}
