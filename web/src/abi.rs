//! Граница с JavaScript: простые функции, без генераторов обёрток.

use crate::{Core, Host};
use protocol::Dir;
use std::cell::RefCell;

#[link(wasm_import_module = "env")]
extern "C" {
    fn js_send(ptr: *const u8, len: usize);
    fn js_event(ptr: *const u8, len: usize);
    fn js_random(ptr: *mut u8, len: usize);
}

/// Случайные числа для ключей даёт браузер.
#[no_mangle]
unsafe extern "Rust" fn __getrandom_v03_custom(dest: *mut u8, len: usize) -> Result<(), getrandom::Error> {
    js_random(dest, len);
    Ok(())
}

struct Page;

impl Host for Page {
    fn send(&mut self, b: &[u8]) {
        unsafe { js_send(b.as_ptr(), b.len()) }
    }
    fn event(&mut self, text: &str) {
        unsafe { js_event(text.as_ptr(), text.len()) }
    }
}

thread_local! {
    static CORE: RefCell<Core<Page>> = RefCell::new(Core::new(Page));
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(vec![]) };
}

fn core<T>(f: impl FnOnce(&mut Core<Page>) -> T) -> T {
    CORE.with_borrow_mut(f)
}

/// Место под входные данные; действительно до следующего вызова.
#[no_mangle]
pub extern "C" fn reserve(len: usize) -> *mut u8 {
    INPUT.with_borrow_mut(|b| {
        b.clear();
        b.resize(len, 0);
        b.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn about() {
    core(|c| c.about())
}

#[no_mangle]
pub extern "C" fn open() -> bool {
    core(|c| c.open().is_ok())
}

/// `false` — данные испорчены, соединение надо закрыть.
#[no_mangle]
pub extern "C" fn receive(now: f64) -> bool {
    INPUT.with_borrow(|b| core(|c| c.receive(b, now).is_ok()))
}

#[no_mangle]
pub extern "C" fn command() -> bool {
    INPUT.with_borrow(|b| core(|c| c.command(b).is_ok()))
}

#[no_mangle]
pub extern "C" fn file() {
    INPUT.with_borrow(|b| core(|c| c.file(b)))
}

/// `dir`: 0–3 по порядку `Dir::ALL`, иначе — стоять.
#[no_mangle]
pub extern "C" fn input(dir: usize, fire: bool, now: f64) {
    let _ = core(|c| c.input(Dir::ALL.get(dir).copied(), fire, now));
}

#[no_mangle]
pub extern "C" fn frame(now: f64) -> bool {
    core(|c| c.frame(now))
}

#[no_mangle]
pub extern "C" fn light() -> *const u8 {
    core(|c| c.light().as_ptr())
}

#[no_mangle]
pub extern "C" fn tile(x: i32, y: i32, side: i32, time: f32) -> *const u8 {
    core(|c| c.tile((x, y), side, time).as_ptr())
}
