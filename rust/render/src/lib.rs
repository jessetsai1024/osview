//! OSView 的繪圖層：把 osview_core 的 Snapshot 畫成仿工作管理員效能頁的畫面。只依賴 Skia 的 Canvas，
//! 不知道畫在視窗、D3D 還是 PNG 上。對應 C# 版的 Rendering/。

// gfx、pagekit 的繪圖函式刻意與 C# 版 Gfx.cs、PageKit.cs 的參數一一對應（兩版一起維護時好對照），所以參數會超過 7 個
#![allow(clippy::too_many_arguments)]

pub mod dashboard;
pub mod format;
pub mod gfx;
pub mod pagekit;
pub mod pages;
pub mod smoother;
pub mod theme;

pub use dashboard::{Dashboard, PageKind, PageRef};