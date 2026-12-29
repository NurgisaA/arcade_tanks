//! Общее состояние сервера: комнаты, сессии, лобби.

use crate::game::{MapPool, MapSource};
use crate::room::{self, Cmd, Setup};
use crate::store::{key, Store};
use protocol::crypto::ServerKey;
use protocol::*;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};

pub const OUT_QUEUE: usize = 512;
/// При такой очереди кадры пропускаем: старый снимок всё равно бесполезен.
const SNAPSHOT_BACKLOG: usize = 6;
const MAX_ROOMS: usize = 50;
const MAX_CONN_PER_IP: usize = 16;
const NEW_NAMES_PER_HOUR: usize = 30;

/// Отправляющая сторона подключённого клиента.
#[derive(Clone)]
pub struct Peer {
    pub id: u32,
    pub name: String,
    pub tx: mpsc::Sender<Arc<[u8]>>,
    pub kick: Arc<Notify>,
}

pub fn pack(msg: &ServerMsg) -> Arc<[u8]> {
    encode(msg).expect("сообщение сервера помещается в кадр").into()
}

impl Peer {
    pub fn send(&self, msg: &ServerMsg) {
        self.send_raw(pack(msg));
    }

    /// Надёжное сообщение: если клиент не успевает читать — отключаем.
    pub fn send_raw(&self, bytes: Arc<[u8]>) {
        if self.tx.try_send(bytes).is_err() {
            self.kick.notify_one();
        }
    }

    pub fn send_snapshot(&self, ack: (u32, u32), snap: Snapshot) {
        if self.tx.max_capacity() - self.tx.capacity() < SNAPSHOT_BACKLOG {
            self.send(&ServerMsg::Snapshot { ack, snap });
        }
    }
}

pub struct RoomHandle {
    pub tx: mpsc::Sender<Cmd>,
    pub info: Arc<Mutex<RoomInfo>>,
    /// Карта текущего раунда, какой она была на старте.
    pub map: Arc<Mutex<Arc<MapData>>>,
}

pub struct Hub {
    pub name: String,
    pub key: ServerKey,
    pub max_players: usize,
    pub store: Store,
    pub maps: MapPool,
    pub rooms: Mutex<BTreeMap<u32, RoomHandle>>,
    lobby: Mutex<HashMap<u32, Peer>>,
    /// Подключённые игроки и номера их комнат.
    sessions: Mutex<HashMap<String, (Peer, Option<u32>)>>,
    per_ip: Mutex<HashMap<IpAddr, usize>>,
    registrations: Mutex<HashMap<IpAddr, Vec<Instant>>>,
    ids: AtomicU32,
}

impl Hub {
    pub fn new(name: String, key: ServerKey, max_players: usize, store: Store) -> Arc<Self> {
        Arc::new(Self {
            name,
            key,
            max_players,
            store,
            maps: MapPool::default(),
            rooms: Mutex::default(),
            lobby: Mutex::default(),
            sessions: Mutex::default(),
            per_ip: Mutex::default(),
            registrations: Mutex::default(),
            ids: AtomicU32::new(1),
        })
    }

    pub fn next_id(&self) -> u32 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    // ------------------------------------------------------------ сессии

    pub fn ip_enter(&self, ip: IpAddr) -> bool {
        let mut m = self.per_ip.lock().unwrap();
        if m.values().sum::<usize>() >= self.max_players {
            return false;
        }
        let n = m.entry(ip).or_default();
        if *n >= MAX_CONN_PER_IP {
            return false;
        }
        *n += 1;
        true
    }

    pub fn ip_exit(&self, ip: IpAddr) {
        let mut m = self.per_ip.lock().unwrap();
        if let Some(n) = m.get_mut(&ip) {
            *n -= 1;
            if *n == 0 {
                m.remove(&ip);
            }
        }
    }

    pub fn may_register(&self, ip: IpAddr) -> bool {
        let mut m = self.registrations.lock().unwrap();
        m.retain(|_, v| {
            v.retain(|t| t.elapsed() < Duration::from_secs(3600));
            !v.is_empty()
        });
        let v = m.entry(ip).or_default();
        v.push(Instant::now());
        v.len() <= NEW_NAMES_PER_HOUR
    }

    /// Новый вход под тем же именем вытесняет старое соединение.
    pub fn session_open(&self, peer: &Peer) {
        let new = (peer.clone(), None);
        if let Some((old, _)) = self.sessions.lock().unwrap().insert(key(&peer.name), new) {
            old.send(&ServerMsg::Fatal("Вход выполнен с другого устройства".into()));
            old.kick.notify_one();
        }
    }

    pub fn session_close(&self, peer: &Peer) {
        self.lobby.lock().unwrap().remove(&peer.id);
        let mut s = self.sessions.lock().unwrap();
        if s.get(&key(&peer.name)).is_some_and(|(p, _)| p.id == peer.id) {
            s.remove(&key(&peer.name));
        }
    }

    /// Игрок теперь в комнате, а если её нет — в лобби.
    pub fn move_to(&self, peer: &Peer, room: Option<u32>) {
        // Блокировки берём по очереди, а не вместе.
        {
            let mut lobby = self.lobby.lock().unwrap();
            if room.is_some() {
                lobby.remove(&peer.id);
            } else {
                lobby.insert(peer.id, peer.clone());
            }
        }
        // Вытесненное соединение не должно менять место нового.
        if let Some((p, place)) = self.sessions.lock().unwrap().get_mut(&key(&peer.name)) {
            if p.id == peer.id {
                *place = room;
            }
        }
    }

    /// Кто подключён, для игрока `me`: он сам первым, остальные по алфавиту.
    pub fn online_list(&self, me: &str) -> ServerMsg {
        let me = key(me);
        let mut all: Vec<_> = (self.sessions.lock().unwrap().iter())
            .map(|(k, (p, room))| (*k != me, k.clone(), OnlinePlayer { name: p.name.clone(), room: *room }))
            .collect();
        all.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let total = all.len() as u32;
        ServerMsg::Online { players: all.into_iter().take(MAX_ONLINE).map(|p| p.2).collect(), total }
    }

    pub fn online(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    pub fn lobby_chat(&self, from: &str, text: String) {
        let bytes =
            pack(&ServerMsg::Chat { scope: ChatScope::Lobby, from: from.into(), team: Team::Solo, text });
        for p in self.lobby.lock().unwrap().values() {
            p.send_raw(bytes.clone());
        }
    }

    // ------------------------------------------------------------ комнаты

    /// Превращает выбор игрока в источник карт. Присланную карту проверяем
    /// заново: клиенту верить нельзя.
    pub fn map_source(&self, choice: MapChoice, mode: Mode) -> Result<MapSource, String> {
        let map = match choice {
            MapChoice::Random(size) => return Ok(MapSource::Random(size)),
            MapChoice::Server(name) => {
                let maps = self.maps.read().unwrap();
                maps.iter().find(|m| m.name == name).cloned().ok_or("Этой карты на сервере уже нет")?
            }
            MapChoice::Custom(map) => {
                map.validate().map_err(|e| format!("Карта не подходит: {e}"))?;
                map
            }
        };
        if mode == Mode::Ctf && map.bases.is_none() {
            return Err("На этой карте нет баз для захвата флага".into());
        }
        Ok(MapSource::Fixed(map))
    }

    pub fn room_list(&self) -> Vec<RoomInfo> {
        self.rooms.lock().unwrap().values().map(|r| r.info.lock().unwrap().clone()).collect()
    }

    /// Карта для превью. У комнаты версия в ответе — действительная, даже если
    /// клиент спросил про уже сменившуюся.
    pub fn preview(&self, of: MapRef) -> Option<ServerMsg> {
        match of {
            MapRef::Room { room, .. } => {
                let rooms = self.rooms.lock().unwrap();
                let r = rooms.get(&room)?;
                // Порядок блокировок тот же, что при смене карты в комнате.
                let info = r.info.lock().unwrap();
                let map = r.map.lock().unwrap().as_ref().clone();
                Some(ServerMsg::Preview { of: MapRef::Room { room, version: info.map_version }, map })
            }
            MapRef::Server(name) => {
                let maps = self.maps.read().unwrap();
                let mut map = maps.iter().find(|m| m.name == name)?.clone();
                drop(maps);
                map.points = map.points_or_auto();
                Some(ServerMsg::Preview { of: MapRef::Server(name), map })
            }
        }
    }

    pub fn room_tx(&self, id: u32) -> Option<mpsc::Sender<Cmd>> {
        self.rooms.lock().unwrap().get(&id).map(|r| r.tx.clone())
    }

    pub fn create_room(self: &Arc<Self>, setup: Setup) -> Result<u32, String> {
        let mut rooms = self.rooms.lock().unwrap();
        if rooms.len() >= MAX_ROOMS {
            return Err("Слишком много комнат, зайдите в существующую".into());
        }
        let id = self.next_id();
        rooms.insert(id, room::start(self.clone(), id, setup));
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_list_is_limited_and_keeps_places() {
        let store = Store::open("нет такого файла".into()).unwrap();
        let hub = Hub::new("x".into(), ServerKey::generate().unwrap(), 200, store);
        let peer = |id: u32| {
            let name = format!("Игрок{id:03}");
            Peer { id, name, tx: mpsc::channel(4).0, kick: Arc::default() }
        };
        (0..200).for_each(|id| hub.session_open(&peer(id)));
        hub.move_to(&peer(199), Some(7));
        // То же имя с другого соединения: старое уже ничего не меняет.
        hub.move_to(&Peer { id: 999, ..peer(199) }, None);
        let msg = hub.online_list("игрок199");
        assert!(pack(&msg).len() < 4096);
        let ServerMsg::Online { players, total } = msg else { panic!() };
        assert_eq!((players.len(), total), (MAX_ONLINE, 200));
        assert_eq!(players[0], OnlinePlayer { name: "Игрок199".into(), room: Some(7) });
        assert_eq!(players[1], OnlinePlayer { name: "Игрок000".into(), room: None });
    }
}
