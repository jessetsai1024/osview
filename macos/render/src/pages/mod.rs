//! 右側內容區的各個頁面。每頁一個模組，都只依賴 gfx、pagekit、theme、format 與 Snapshot。

pub mod ane;
pub mod apps;
pub mod bandwidth;
pub mod battery;
pub mod cpu;
pub mod disk;
pub mod gpu;
pub mod memory;
pub mod network;
pub mod ports;
pub mod power;
