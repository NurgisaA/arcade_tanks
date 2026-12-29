//! Одиночная игра: рядом поднимается обычный сервер, доступный только с этого
//! компьютера. Правила и боты те же, отдельной «локальной» логики нет.

use crate::profile;
use protocol::Skill;
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use std::{env, io, thread};

/// Порт постоянный, чтобы профиль игрока находился при следующем запуске.
const ADDR: ([u8; 4], u16) = ([127, 0, 0, 1], 7879);

pub struct Solo(Child);

fn skill_name(skill: Skill) -> &'static str {
    match skill {
        Skill::Easy => "easy",
        Skill::Normal => "normal",
        Skill::Hard => "hard",
        Skill::Neuro => "neuro",
    }
}

pub fn start(skill: Skill) -> io::Result<Solo> {
    let exe = env::current_exe()?.with_file_name(format!("tanks-server{}", env::consts::EXE_SUFFIX));
    if !exe.exists() {
        let text = format!("нет файла {}; соберите проект целиком: cargo build --release", exe.display());
        return Err(io::Error::new(io::ErrorKind::NotFound, text));
    }
    let addr = SocketAddr::from(ADDR);
    let data = profile::dir().unwrap_or_else(env::temp_dir).join("solo");
    let child = Command::new(exe)
        .args(["--bind", &addr.to_string(), "--no-discovery", "--no-update-check", "--name", "Игра с ботами"])
        .args(["--skill", skill_name(skill)])
        .arg("--data")
        .arg(data)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut solo = Solo(child);
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(60));
        if solo.0.try_wait()?.is_some() {
            let text = format!("порт {} занят (возможно, одиночная игра уже открыта)", addr.port());
            return Err(io::Error::new(io::ErrorKind::AddrInUse, text));
        }
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return Ok(solo);
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "сервер не ответил"))
}

impl Solo {
    pub fn address(&self) -> String {
        SocketAddr::from(ADDR).to_string()
    }
}

impl Drop for Solo {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
