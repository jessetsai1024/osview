//! OSView Mac 版的繪圖層：把 osview_model 的 Snapshot 畫成仿工作管理員效能頁的畫面。只依賴 Skia 的 Canvas，
//! 不知道畫在 Metal 視窗還是 PNG 上。從 Windows Rust 版的 render crate 移植，頁面依 Mac 讀得到的資料重排。

// gfx、pagekit 的繪圖函式刻意與 Windows 版的參數一一對應（兩版一起維護時好對照），所以參數會超過 7 個
#![allow(clippy::too_many_arguments)]

pub mod dashboard;
pub mod format;
pub mod gfx;
pub mod pagekit;
pub mod pages;
pub mod smoother;
pub mod theme;

pub use dashboard::{Dashboard, PageKind, PageRef};
