//! Запись боя по ходу матча. Нужна и комнатам, и среде обучения.

use crate::game::Game;
use protocol::demo::Writer;
use protocol::{Report, ServerMsg};

/// Слишком длинный бой не записываем: место в памяти сервера не бесконечно.
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub struct Recorder {
    out: Writer,
    started: bool,
}

impl Recorder {
    /// Записывает такт. `news` — то, что в этот такт разослано всем.
    pub fn frame(&mut self, g: &Game, mut news: Vec<ServerMsg>) {
        if !std::mem::replace(&mut self.started, true) {
            news.retain(|m| !matches!(m, ServerMsg::Map(_) | ServerMsg::Tiles(_) | ServerMsg::Roster(_)));
            news.splice(0..0, [ServerMsg::Map(g.map.data()), ServerMsg::Roster(g.roster())]);
        }
        if self.out.size() < MAX_BYTES {
            self.out.frame(g.now(), news, g.views());
        }
    }

    pub fn finish(self, g: &Game, report: Report) -> Option<Vec<u8>> {
        (self.out.size() < MAX_BYTES).then(|| self.out.finish(g.mode, report))
    }
}
