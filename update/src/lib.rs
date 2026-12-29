//! Проверка новой версии на GitHub. Только сообщает о ней: ничего не скачивает
//! и не запускает. Без сети или при любой ошибке просто молчит.

use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Страница, где всегда лежит последний выпуск.
pub const PAGE: &str = "https://github.com/NurgisaA/arcade_tanks/releases/latest";
const API: &str = "https://api.github.com/repos/NurgisaA/arcade_tanks/releases/latest";
/// Ответ GitHub — несколько килобайт; больше не читаем.
const MAX_ANSWER: u64 = 512 * 1024;

type Version = (u32, u32, u32);

/// «v1.2.3» или «1.2.3». Всё остальное (в том числе пробные выпуски) — не версия.
fn parse(s: &str) -> Option<Version> {
    let mut parts = s.strip_prefix('v').unwrap_or(s).split('.').map(|p| p.parse().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Новая версия, если выпуск свежее нашей. Строка собрана из чисел, поэтому
/// чужой текст в терминал не попадёт.
fn newer(current: &str, tag: &str) -> Option<String> {
    let (ours, theirs) = (parse(current)?, parse(tag)?);
    (theirs > ours).then(|| format!("{}.{}.{}", theirs.0, theirs.1, theirs.2))
}

fn ask() -> Option<String> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let mut answer = agent
        .get(API)
        .header("User-Agent", "arcade-tanks")
        .header("Accept", "application/vnd.github+json")
        .call()
        .ok()?;
    let body = answer.body_mut().with_config().limit(MAX_ANSWER).read_to_vec().ok()?;
    let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
    newer(CURRENT, json.get("tag_name")?.as_str()?)
}

/// Проверяет в фоне. В канал придёт номер новой версии, если она есть.
pub fn check() -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || ask().map(|v| tx.send(v)));
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_later_release_counts() {
        assert_eq!(newer("0.1.0", "v0.2.0").as_deref(), Some("0.2.0"));
        assert_eq!(newer("0.9.0", "v0.10.0").as_deref(), Some("0.10.0"));
        for tag in ["v0.1.0", "v0.0.9", "0.1", "v1.0.0-beta", "v1.2.3.4", "\x1b[2J", ""] {
            assert_eq!(newer("0.1.0", tag), None, "{tag:?}");
        }
        assert!(parse(CURRENT).is_some());
    }
}
