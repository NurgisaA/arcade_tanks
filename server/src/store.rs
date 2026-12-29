//! Аккаунты и таблица лидеров. Меняет их только сервер.

use protocol::LeaderEntry;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::{fs, io};

const TOP: usize = 15;
const MAX_ACCOUNTS: usize = 100_000;

#[derive(Serialize, Deserialize, Clone, Default)]
struct Account {
    name: String,
    /// Храним только хеш: утечка файла не позволит войти под чужим именем.
    token_hash: String,
    kills: u32,
    deaths: u32,
    captures: u32,
    /// Взятые контрольные точки; в старых файлах поля нет.
    #[serde(default)]
    points_taken: u32,
    wins: u32,
    games: u32,
}

impl Account {
    fn points(&self) -> u32 {
        self.kills
            .saturating_mul(10)
            .saturating_add(self.captures.saturating_mul(30))
            .saturating_add(self.points_taken.saturating_mul(5))
            .saturating_add(self.wins.saturating_mul(50))
    }
}

#[derive(Default)]
struct Inner {
    accounts: BTreeMap<String, Account>,
    dirty: bool,
}

pub struct Store {
    path: PathBuf,
    inner: Mutex<Inner>,
}

#[derive(Clone, Copy)]
pub enum Stat {
    Kill,
    Death,
    Capture,
    Point,
    Game,
    Win,
}

/// Ключ аккаунта: регистр в имени не важен.
pub fn key(name: &str) -> String {
    name.to_lowercase()
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

impl Store {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let accounts = match fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { path, inner: Mutex::new(Inner { accounts, dirty: false }) })
    }

    pub fn exists(&self, name: &str) -> bool {
        self.inner.lock().unwrap().accounts.contains_key(&key(name))
    }

    /// Вход. Для нового имени возвращает свежий секретный токен.
    pub fn login(&self, name: &str, token: Option<&str>) -> Result<(String, Option<String>), String> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(a) = inner.accounts.get(&key(name)) {
            return if token.is_some_and(|t| hash(t) == a.token_hash) {
                Ok((a.name.clone(), None))
            } else {
                Err("Имя занято. Если оно ваше — входите с того же компьютера, что и в первый раз".into())
            };
        }
        if inner.accounts.len() >= MAX_ACCOUNTS {
            return Err("Сервер не принимает новых игроков".into());
        }
        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let account = Account { name: name.into(), token_hash: hash(&token), ..Default::default() };
        inner.accounts.insert(key(name), account);
        inner.dirty = true;
        Ok((name.into(), Some(token)))
    }

    pub fn add(&self, name: &str, stat: Stat) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(a) = inner.accounts.get_mut(&key(name)) {
            let field = match stat {
                Stat::Kill => &mut a.kills,
                Stat::Death => &mut a.deaths,
                Stat::Capture => &mut a.captures,
                Stat::Point => &mut a.points_taken,
                Stat::Game => &mut a.games,
                Stat::Win => &mut a.wins,
            };
            *field = field.saturating_add(1);
            inner.dirty = true;
        }
    }

    pub fn leaderboard(&self, name: &str) -> (Vec<LeaderEntry>, Option<LeaderEntry>) {
        let inner = self.inner.lock().unwrap();
        let mut list: Vec<&Account> = inner.accounts.values().filter(|a| a.points() > 0).collect();
        list.sort_by(|a, b| b.points().cmp(&a.points()).then(a.deaths.cmp(&b.deaths)));
        let entry = |(i, a): (usize, &&Account)| LeaderEntry {
            rank: i as u32 + 1,
            name: a.name.clone(),
            points: a.points(),
            kills: a.kills,
            deaths: a.deaths,
            wins: a.wins,
        };
        let you = list.iter().enumerate().find(|(_, a)| key(&a.name) == key(name)).map(entry);
        (list.iter().enumerate().take(TOP).map(entry).collect(), you)
    }

    /// Атомарная запись: во временный файл с последующей заменой.
    pub fn save(&self) -> io::Result<()> {
        let json = {
            let mut inner = self.inner.lock().unwrap();
            if !inner.dirty {
                return Ok(());
            }
            inner.dirty = false;
            serde_json::to_vec_pretty(&inner.accounts)?
        };
        let write = || {
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("tmp");
            fs::write(&tmp, json)?;
            fs::rename(&tmp, &self.path)
        };
        write().inspect_err(|_| self.inner.lock().unwrap().dirty = true)
    }
}
