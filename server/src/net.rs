//! Расчёт обученной сети на процессоре. Устройство — как в train/model.py,
//! веса выгружает train/export.py.

use crate::game::neural::{Act, CHANNELS, FACTS, SIDE};
use rand::Rng;
use std::sync::OnceLock;

static WEIGHTS: &[u8] = include_bytes!("../models/neuro.bin");

/// Число из половинной точности; бесконечностей в весах не бывает.
fn half(b: [u8; 2]) -> f32 {
    let v = u16::from_le_bytes(b) as i32;
    let (exp, frac) = (v >> 10 & 31, (v & 1023) as f32);
    let size = if exp == 0 { frac * 2f32.powi(-24) } else { (1024.0 + frac) * 2f32.powi(exp - 25) };
    if v >> 15 == 1 {
        -size
    } else {
        size
    }
}

struct Linear {
    /// Строка весов на каждый выход.
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Linear {
    fn run(&self, x: &[f32], relu: bool) -> Vec<f32> {
        let row = |(w, b): (&[f32], &f32)| {
            // Восемь сумм сразу: так компилятор считает их векторно.
            let mut sums = [0f32; 8];
            for (w, x) in w.as_chunks::<8>().0.iter().zip(x.as_chunks::<8>().0) {
                for k in 0..8 {
                    sums[k] += w[k] * x[k];
                }
            }
            let tail = x.len() / 8 * 8;
            let rest: f32 = w[tail..].iter().zip(&x[tail..]).map(|(w, x)| w * x).sum();
            let v = sums.iter().sum::<f32>() + rest + b;
            if relu {
                v.max(0.0)
            } else {
                v
            }
        };
        self.w.chunks_exact(x.len()).zip(&self.b).map(row).collect()
    }
}

/// Свёртка 3×3 через клетку. Каналы лежат рядом: так быстрее.
struct Conv {
    /// Для каждого входного канала и места в окне — веса всех выходов.
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Conv {
    fn new(w: Vec<f32>, b: Vec<f32>) -> Self {
        let (n, row) = (b.len(), w.len() / b.len());
        let turned = (0..row).flat_map(|k| (0..n).map(move |o| o * row + k)).map(|k| w[k]).collect();
        Self { w: turned, b }
    }

    fn run(&self, x: &[f32], side: usize) -> Vec<f32> {
        let (n, out) = (self.b.len(), (side - 3) / 2 + 1);
        let inputs = x.len() / side / side;
        let mut y = self.b.repeat(out * out);
        // Идём от входов: карта почти вся из нулей, их пропускаем.
        for (i, v) in x.iter().enumerate().filter(|(_, v)| **v != 0.0) {
            let (c, r, q) = (i % inputs, i / inputs / side, i / inputs % side);
            for dr in (0..3).filter(|d| r >= *d && (r - d) % 2 == 0 && (r - d) / 2 < out) {
                for dq in (0..3).filter(|d| q >= *d && (q - d) % 2 == 0 && (q - d) / 2 < out) {
                    let at = ((r - dr) / 2 * out + (q - dq) / 2) * n;
                    let from = (c * 9 + dr * 3 + dq) * n;
                    for (y, w) in y[at..at + n].iter_mut().zip(&self.w[from..from + n]) {
                        *y += w * v;
                    }
                }
            }
        }
        y.iter_mut().for_each(|v| *v = v.max(0.0));
        y
    }
}

/// Меняет порядок: из «канал за каналом» в «клетка за клеткой» и обратно.
fn turn(x: &[f32], rows: usize) -> Vec<f32> {
    let row = x.len() / rows;
    (0..row).flat_map(|k| (0..rows).map(move |r| r * row + k)).map(|k| x[k]).collect()
}

pub struct Net {
    c1: Conv,
    c2: Conv,
    g: Linear,
    f: Linear,
    h1: Linear,
    h2: Linear,
    heads: [Linear; 3],
}

impl Net {
    /// Встроенная сеть.
    pub fn get() -> &'static Self {
        static NET: OnceLock<Net> = OnceLock::new();
        NET.get_or_init(|| Self::parse(WEIGHTS))
    }

    fn parse(bytes: &[u8]) -> Self {
        let mut rest = bytes.as_chunks::<2>().0.iter().map(|b| half(*b));
        let mut take = |n: usize| {
            let v: Vec<f32> = rest.by_ref().take(n).collect();
            assert_eq!(v.len(), n, "файл весов короче, чем нужно");
            v
        };
        let mut linear = |x: usize, y: usize, k: usize| (take(x * y * k), take(y));
        let mut conv = |x, y| {
            let (w, b) = linear(x, y, 9);
            Conv::new(w, b)
        };
        let (c1, c2) = (conv(CHANNELS, 24), conv(24, 48));
        let mut full = |x, y| {
            let (w, b) = linear(x, y, 1);
            Linear { w, b }
        };
        Self {
            c1,
            c2,
            g: full(48 * 16, 128),
            f: full(FACTS, 256),
            h1: full(384, 256),
            h2: full(256, 192),
            heads: [full(192, 5), full(192, 2), full(192, 2)],
        }
    }

    fn run(&self, grid: &[u8], facts: &[f32]) -> [Vec<f32>; 3] {
        let x: Vec<f32> = grid.iter().map(|v| *v as f32).collect();
        let x = self.c2.run(&self.c1.run(&turn(&x, CHANNELS), SIDE), (SIDE - 3) / 2 + 1);
        let mut x = self.g.run(&turn(&x, 16), true);
        x.extend(self.f.run(facts, true));
        let x = self.h2.run(&self.h1.run(&x, true), true);
        [0, 1, 2].map(|k| self.heads[k].run(&x, false))
    }

    /// Решение: случайное, но с вероятностями сети.
    pub fn decide(&self, grid: &[u8], facts: &[f32], rng: &mut impl Rng) -> Act {
        let [go, fire, build] = self.run(grid, facts).map(|h| {
            let top = h.iter().copied().fold(f32::MIN, f32::max);
            let p: Vec<f32> = h.iter().map(|v| (v - top).exp()).collect();
            let mut left = rng.gen::<f32>() * p.iter().sum::<f32>();
            p.iter().position(|p| {
                left -= p;
                left < 0.0
            })
        });
        let yes = |v: Option<usize>| v == Some(1);
        Act { go: go.unwrap_or(0) as u8, fire: yes(fire), build: yes(build) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::neural::GRID;

    #[test]
    fn answers_match_the_trained_network() {
        let grid: Vec<u8> = (0..GRID).map(|k| (k * 7919 % 11 == 0) as u8).collect();
        let facts: Vec<f32> = (0..FACTS).map(|k| ((k * 37 % 101) as f32 - 50.0) / 50.0).collect();
        let ours = Net::get().run(&grid, &facts).concat();
        let theirs = include_str!("../models/neuro.check").split_whitespace();
        let theirs: Vec<f32> = theirs.map(|v| v.parse().unwrap()).collect();
        assert_eq!(ours.len(), theirs.len());
        for (a, b) in ours.iter().zip(&theirs) {
            assert!((a - b).abs() < 0.03 + b.abs() * 0.01, "{ours:?}\n{theirs:?}");
        }
    }

    #[test]
    fn half_precision_is_read_correctly() {
        for (bits, v) in [(0x3c00u16, 1.0), (0xc000, -2.0), (0x3555, 0.33325195), (1, 5.9604645e-8), (0, 0.0)]
        {
            assert_eq!(half(bits.to_le_bytes()), v);
        }
    }
}
