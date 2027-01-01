//! Мост к Python: пачка матчей за простым интерфейсом C (см. train/env.py).
//!
//! Все массивы выделяет Python; их размеры он узнаёт из `gym_sizes`.

use protocol::{MapData, Mode, Size, Skill};
use std::ffi::{c_char, CStr};
use std::sync::Arc;
use tanks_server::gym::{Arena, Lesson, Setup, Slot, GAINS, SIZES};
use tanks_server::neural::Act;

pub struct Gym {
    arenas: Vec<Arena>,
    /// Сколько обучаемых в каждом матче.
    counts: Vec<usize>,
    threads: usize,
}

/// Настройка матча: режим, танков, обучаемых, пополам, сложность (−1 — любая),
/// учитель, секунд, процент готовых карт, размер случайной карты, метки,
/// урок (0 — обычный матч).
type Config = [i32; 11];

fn setup(c: &Config) -> Setup {
    Setup {
        mode: Mode::ALL[c[0] as usize],
        tanks: c[1] as usize,
        learners: c[2] as usize,
        split: c[3] != 0,
        skill: usize::try_from(c[4]).ok().map(|k| Skill::ALL[k]),
        teacher: c[5] != 0,
        secs: c[6] as u32,
        authored: c[7] as u32,
        size: Size::ALL[c[8] as usize],
        calls: c[9] != 0,
        lesson: (c[10] > 0).then(|| Lesson::ALL[c[10] as usize - 1]),
    }
}

/// Указатели на массивы Python; каждый поток пишет только в свои строки.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Out {
    grid: *mut u8,
    facts: *mut f32,
    gains: *mut f32,
    done: *mut u8,
    alive: *mut u8,
    label: *mut u8,
}
unsafe impl Send for Out {}
unsafe impl Sync for Out {}

impl Out {
    /// # Safety
    /// Массивы должны вмещать строку `k`, и никто другой её не трогает.
    unsafe fn slot<'a>(self, k: usize) -> Slot<'a> {
        let (grid, facts) = SIZES;
        Slot {
            grid: std::slice::from_raw_parts_mut(self.grid.add(k * grid), grid),
            facts: std::slice::from_raw_parts_mut(self.facts.add(k * facts), facts),
            gains: std::slice::from_raw_parts_mut(self.gains.add(k * GAINS), GAINS),
            done: &mut *self.done.add(k),
            alive: &mut *self.alive.add(k),
            label: std::slice::from_raw_parts_mut(self.label.add(k * 3), 3),
        }
    }
}

/// # Safety
/// `out` — массив из трёх чисел.
#[no_mangle]
pub unsafe extern "C" fn gym_sizes(out: *mut i32) {
    for (k, v) in [SIZES.0, SIZES.1, GAINS].into_iter().enumerate() {
        *out.add(k) = v as i32;
    }
}

/// # Safety
/// `configs` — `n` настроек подряд, `maps` — путь к папке карт или null.
#[no_mangle]
pub unsafe extern "C" fn gym_new(
    configs: *const Config,
    n: usize,
    seed: u64,
    threads: usize,
    maps: *const c_char,
) -> *mut Gym {
    let maps: Vec<MapData> = if maps.is_null() {
        vec![]
    } else {
        let dir = CStr::from_ptr(maps).to_string_lossy().into_owned();
        protocol::load_dir(dir.as_ref()).0
    };
    let maps = Arc::new(maps);
    let configs = std::slice::from_raw_parts(configs, n);
    let make = |(k, c): (usize, &Config)| Arena::new(setup(c), maps.clone(), seed + k as u64 * 7919);
    Box::into_raw(Box::new(Gym {
        arenas: configs.iter().enumerate().map(make).collect(),
        counts: configs.iter().map(|c| c[2] as usize).collect(),
        threads: threads.max(1),
    }))
}

/// # Safety
/// `g` получен от `gym_new`; `acts` — по три байта на обучаемого, null — только
/// посмотреть вокруг.
#[no_mangle]
pub unsafe extern "C" fn gym_step(g: *mut Gym, acts: *const u8, out: *const Out) {
    let (g, out) = (&mut *g, *out);
    let total: usize = g.counts.iter().sum();
    let acts = (!acts.is_null()).then(|| std::slice::from_raw_parts(acts, total * 3));
    let part = g.arenas.len().div_ceil(g.threads);
    std::thread::scope(|scope| {
        let mut first = 0;
        for (arenas, counts) in g.arenas.chunks_mut(part).zip(g.counts.chunks(part)) {
            let start = first;
            first += counts.iter().sum::<usize>();
            scope.spawn(move || {
                let mut at = start;
                for (a, n) in arenas.iter_mut().zip(counts) {
                    let mut slots: Vec<Slot> = (at..at + n).map(|k| out.slot(k)).collect();
                    match acts {
                        None => a.look(&mut slots),
                        Some(acts) => {
                            let act = |c: &[u8]| Act { go: c[0], fire: c[1] != 0, build: c[2] != 0 };
                            let mine: Vec<Act> = acts[at * 3..(at + n) * 3].chunks(3).map(act).collect();
                            a.step(&mine, &mut slots);
                        }
                    }
                    at += n;
                }
            });
        }
    });
}

/// Новая настройка матча `k`; число обучаемых менять нельзя.
///
/// # Safety
/// `g` получен от `gym_new`, `config` указывает на настройку.
#[no_mangle]
pub unsafe extern "C" fn gym_configure(g: *mut Gym, k: usize, config: *const Config) {
    let g = &mut *g;
    if (*config)[2] as usize == g.counts[k] {
        g.arenas[k].configure(setup(&*config));
    }
}

/// # Safety
/// `g` получен от `gym_new`.
#[no_mangle]
pub unsafe extern "C" fn gym_record(g: *mut Gym, k: usize, on: bool) {
    let g = &mut *g;
    g.arenas[k].record(on);
}

/// Сохраняет запись последнего законченного матча; 1 — сохранено.
///
/// # Safety
/// `g` получен от `gym_new`, `path` — строка C.
#[no_mangle]
pub unsafe extern "C" fn gym_save_demo(g: *mut Gym, k: usize, path: *const c_char) -> i32 {
    let path = CStr::from_ptr(path).to_string_lossy().into_owned();
    let g = &mut *g;
    let demo = g.arenas[k].ready.take();
    let saved = demo.is_some_and(|b| std::fs::write(path, b).is_ok());
    saved as i32
}

/// # Safety
/// `g` получен от `gym_new` и больше не используется.
#[no_mangle]
pub unsafe extern "C" fn gym_free(g: *mut Gym) {
    drop(Box::from_raw(g));
}
