//! Общее для клиентов в терминале и в браузере: плавное движение, туман войны
//! и фактуры клеток. Ничего не знает ни об экране, ни о сети.

pub mod fog;
pub mod smooth;
pub mod tiles;

pub type Rgb = [u8; 3];

pub fn hash(x: i32, y: i32) -> u32 {
    let h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
    (h ^ (h >> 13)).wrapping_mul(1_274_126_177) >> 16
}
