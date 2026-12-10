//! CPU 頁：逐核心使用率卡片（P-core 在前、E-core 在後，各自分色）、整體使用率環、統計數字與規格表。
//! 版面依核准的 mockup「CPU 頁」。對應 C# 版 CpuPage.cs。

use osview_core::{CoreInfo, Snapshot};
use skia_safe::{Canvas, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

const COLUMNS: usize = 6;

/// 【行為】在 a 內畫整頁。frac 是距離最新取樣過了幾分之一個取樣間隔（給曲線平滑捲動用）。
///   核心卡片外框的亮度跟著 s 裡的使用率走；要它不閃，傳進來的 s 應是 DisplaySmoother 平滑過的快照。
/// 【設計備註】卡片外框直接用傳進來的（已平滑的）使用率，這裡不再自己平滑第二層。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, frac: f32) {
    let topo = &s.static_info.cpu;
    let mut y = pagekit::header(c, a, "CPU", &topo.name);

    // 圖例列
    let mut lx = a.left + gfx::label(c, &format!("過去 {}的使用率 %", format::window(s.window_seconds)), a.left, y, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, y, theme::P_CORE, &format!("P-core × {}　效能核心", topo.performance_core_count()), 12.0);
    if topo.efficient_core_count() > 0 {
        pagekit::legend(c, lx, y, theme::E_CORE, &format!("E-core × {}　節能核心", topo.efficient_core_count()), 12.0);
    }
    gfx::text(c, "100%", a.right, y, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    y += 30.0;

    // 底部區塊高度由規格表決定（比環高）
    let spec = spec_rows(s);
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = 168f32.max(spec_h);
    let grid_bottom = a.bottom - bottom_h - 22.0;

    // 核心卡片：P 在前、E 在後，各自依作業系統順序
    let order: Vec<&CoreInfo> = topo.cores.iter().filter(|k| k.is_performance).chain(topo.cores.iter().filter(|k| !k.is_performance)).collect();
    let rows = order.len().div_ceil(COLUMNS);
    let gap = 10.0;
    let card_w = (a.width() - gap * (COLUMNS - 1) as f32) / COLUMNS as f32;
    // 卡片高度跟著視窗長，但不超過寬度的 0.75 倍，免得大螢幕上變成細長條
    let card_h = ((grid_bottom - y - gap * (rows as f32 - 1.0)) / rows as f32).clamp(70.0, 70f32.max(card_w * 0.75));
    let (mut p_idx, mut e_idx) = (0, 0);
    for (i, core) in order.iter().enumerate() {
        let cx = a.left + (i % COLUMNS) as f32 * (card_w + gap);
        let cy = y + (i / COLUMNS) as f32 * (card_h + gap);
        let label = if core.is_performance {
            p_idx += 1;
            format!("P{}", p_idx - 1)
        } else {
            e_idx += 1;
            format!("E{}", e_idx - 1)
        };
        draw_core(c, Rect::new(cx, cy, cx + card_w, cy + card_h), core, &label, s, frac);
    }

    // 底部：整體使用率環、統計數字、規格表；緊接在卡片下方，卡片長不滿時不留一大片空白
    let grid_end = y + rows as f32 * card_h + (rows as f32 - 1.0) * gap;
    let by = (a.bottom - bottom_h).min(grid_end + 22.0);
    let spec_box = gfx::spec_table(c, a.right, by + (bottom_h - spec_h) / 2.0, &spec);
    let ring_center = Point::new(a.left + 84.0, by + bottom_h / 2.0);
    gfx::ring(c, ring_center, 70.0, 12.0, s.cpu.total / 100.0, theme::P_CORE, -90.0, 360.0, true);
    gfx::text(c, &format!("{:.0}%", s.cpu.total), ring_center.x, ring_center.y - 30.0, 40.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
    gfx::text(c, "整體使用率", ring_center.x, ring_center.y + 20.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);

    let stats_left = a.left + 168.0 + 32.0;
    let stats_w = spec_box.left - 32.0 - stats_left;
    let stats_top = by + (bottom_h - 2.0 * 52.0 - 14.0) / 2.0;
    let pkg = s.cpu.package_temp;
    let temp_color = match pkg {
        Some(t) => theme::temp_color(t, theme::P_CORE),
        None => theme::TEXT_DIM,
    };
    let items = [
        StatItem::new("速度", format!("{:.2} GHz", s.cpu.speed_ghz)),
        StatItem::new("處理程序", format!("{}", s.cpu.processes)),
        StatItem::new("執行緒", format!("{}", s.cpu.threads)),
        StatItem::new("控制代碼", format!("{}", s.cpu.handles)),
        StatItem::new("運作時間", format::uptime(s.cpu.uptime)),
        StatItem::new("封裝溫度", format::temp(pkg))
            .color(temp_color)
            .glow(pkg.map(|_| with_alpha(temp_color, 0.7))),
    ];
    pagekit::stat_grid(c, stats_left, stats_top, stats_w, 3, 66.0, &items, 26.0);
}

// 畫單一核心卡片：標籤、使用率、溫度（有才畫）與迷你曲線。
fn draw_core(c: &Canvas, r: Rect, core: &CoreInfo, label: &str, s: &Snapshot, frac: f32) {
    let color = if core.is_performance { theme::P_CORE } else { theme::E_CORE };
    let u = s.cpu.per_core.get(core.index).copied().unwrap_or(0.0) / 100.0;
    gfx::card(c, r, 10.0, with_alpha(color, 0.12 + u * 0.55), 4.0 + u * 28.0, with_alpha(color, 0.06 + u * 0.4));

    let top = r.top + 7.0;
    gfx::text(c, label, r.left + 9.0, top, 11.0, color, Face::MonoBold, TextAlign::Left);
    gfx::text(c, &format!("{:.0}%", u * 100.0), r.right - 9.0, top, 12.0, theme::TEXT, Face::Mono, TextAlign::Right);
    if let Some(t) = s.cpu.core_temps.get(core.index).copied().flatten() {
        gfx::text(c, &format!("{:.0}°", t), r.center_x(), top, 11.0, theme::temp_color(t, theme::TEXT_DIM), Face::Mono, TextAlign::Center);
    }

    let chart = Rect::new(r.left + 9.0, top + 20.0, r.right - 9.0, r.bottom - 8.0);
    gfx::grid(c, chart, 4, 6);
    gfx::series(c, chart, s.history(&osview_core::keys::cpu_core(core.index)), 100.0, color, frac, SeriesStyle::default());
}

// 規格表各列（基本速度、插槽、核心數目、快取等）。
fn spec_rows(s: &Snapshot) -> Vec<(String, String)> {
    let t = &s.static_info.cpu;
    let mb = |b: u64| format!("{:.1} MB", b as f64 / 1024.0 / 1024.0);
    let cores = if t.efficient_core_count() > 0 {
        format!("{} ({}P + {}E)", t.cores.len(), t.performance_core_count(), t.efficient_core_count())
    } else {
        format!("{}", t.cores.len())
    };
    let base = s.static_info.base_ghz();
    vec![
        ("基本速度".to_string(), if base > 0.0 { format!("{:.2} GHz", base) } else { "—".to_string() }),
        ("插槽".to_string(), format!("{}", t.sockets)),
        ("核心數目".to_string(), cores),
        ("邏輯處理器".to_string(), format!("{}", t.logical_processors)),
        ("虛擬化".to_string(), if s.static_info.virtualization_enabled { "已啟用" } else { "已停用" }.to_string()),
        ("L1 快取".to_string(), mb(t.cache_bytes_by_level[0])),
        ("L2 快取".to_string(), mb(t.cache_bytes_by_level[1])),
        ("L3 快取".to_string(), mb(t.cache_bytes_by_level[2])),
    ]
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 核心卡片外框亮度直接用當次取樣的使用率時，一秒 5 次的 E-core 零碎負載讓外框一閃一閃。
//   現在平滑由 Dashboard 的 DisplaySmoother 統一做（數字與外框都平滑、曲線維持真實值），這裡不要再自己做一層。
// #endregion
