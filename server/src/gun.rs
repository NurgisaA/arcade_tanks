//! Пушка: короткие очереди вместо бесконечной стрельбы.
//!
//! Пулемёт греет ствол (и так же тратит заряд механик): после паузы жар спадает понемногу, а перегретая пушка
//! молчит, пока не остынет совсем. Гаубица расстреливает обойму и меняет её
//! целиком. У рельсотрона один снаряд, и ждать приходится каждый раз.

use super::*;

pub(super) struct Gun {
    /// Сколько ещё выстрелов до перегрева или конца обоймы.
    pub(super) left: u8,
    /// Тактов с последнего выстрела.
    pub(super) idle: u32,
    /// Перегрев или смена обоймы: стрелять нельзя.
    pub(super) jam: bool,
}

impl Gun {
    pub(super) fn new(class: Class) -> Self {
        Self { left: class.stats().burst, idle: IDLE as u32, jam: false }
    }

    /// `rapid` — усиление: всё идёт вдвое быстрее.
    pub(super) fn tick(&mut self, class: Class, rapid: bool) {
        let s = class.stats();
        for _ in 0..1 + rapid as u32 {
            self.idle = self.idle.saturating_add(1);
            if self.left < s.burst && self.idle >= self.pause(class) {
                let back = self.idle - self.pause(class);
                if !class.cools() {
                    self.left = if back >= s.refill { s.burst } else { self.left };
                } else if back > 0 && back.is_multiple_of(s.refill / s.burst as u32) {
                    self.left += 1;
                }
            }
            self.jam &= self.left < s.burst;
        }
    }

    /// Пустую обойму меняют сразу, остальное ждёт паузы в стрельбе.
    fn pause(&self, class: Class) -> u32 {
        if self.jam && !class.cools() {
            0
        } else {
            class.stats().rest
        }
    }

    pub(super) fn shoot(&mut self) {
        self.left = self.left.saturating_sub(1);
        self.idle = 0;
        self.jam = self.left == 0;
    }

    /// Тактов до конца перегрева или смены обоймы.
    pub(super) fn wait(&self, class: Class) -> u32 {
        let s = class.stats();
        let step = if class.cools() { s.refill / s.burst as u32 * s.burst as u32 } else { s.refill };
        if self.jam {
            (self.pause(class) + step).saturating_sub(self.idle)
        } else {
            0
        }
    }
}

impl Tank {
    /// Через сколько тактов пушка сможет выстрелить.
    pub(super) fn ready_in(&self) -> u32 {
        self.cooldown.max(self.gun.wait(self.class))
    }

    /// Можно тратить снаряды на стены: на врага ещё останется.
    pub(super) fn has_spare_shots(&self) -> bool {
        !self.gun.jam && self.gun.left * 2 > self.class.stats().burst
    }
}
