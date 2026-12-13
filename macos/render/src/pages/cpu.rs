//! CPU 頁：逐核心使用率卡片（效能核心一排在上、節能核心一排在下，各自分色，卡上帶各核時脈）、
//! 整體使用率環、統計數字（叢集時脈、溫度、功耗等）與規格表。版面依核准的設計稿 01「原版延續」。

use osview_model::{CoreInfo, Snapshot};
use skia_safe::{Canvas, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

// 一排最多幾張卡；核心更多的晶片（例如 M4 Max 12 顆效能核心）會換成兩排
const MAX_COLUMNS: usize = 6;
const GAP: f32 = 10.0;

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

    // 底部區塊高度由規格表與三列統計決定
    let spec = spec_rows(s);
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let stats_h = 3.0 * 78.0 - 12.0;
    let bottom_h = 168f32.max(spec_h).max(stats_h);
    let grid_bottom = a.bottom - bottom_h - 22.0;

    // 核心卡片：效能核心的排在上、節能核心的排在下；兩種卡片高度比 53:47（效能核心的卡比較寬，也給高一點）
    let p_cores: Vec<&CoreInfo> = topo.cores.iter().filter(|k| k.is_performance).collect();
    let e_cores: Vec<&CoreInfo> = topo.cores.iter().filter(|k| !k.is_performance).collect();
    let p_rows = p_cores.len().div_ceil(MAX_COLUMNS);
    let e_rows = e_cores.len().div_ceil(MAX_COLUMNS);
    let rows = p_rows + e_rows;
    let avail = (grid_bottom - y - GAP * (rows.max(1) as f32 - 1.0)).max(140.0);
    let weight_p = if e_rows == 0 { 1.0 } else if p_rows == 0 { 0.0 } else { 0.53 };
    let p_h = if p_rows > 0 { avail * weight_p / p_rows as f32 } else { 0.0 };
    let e_h = if e_rows > 0 { avail * (1.0 - weight_p) / e_rows as f32 } else { 0.0 };
    let mut row_y = y;
    for (cores, h, perf) in [(&p_cores, p_h, true), (&e_cores, e_h, false)] {
        for chunk in cores.chunks(MAX_COLUMNS) {
            let cols = chunk.len().max(if cores.len() > MAX_COLUMNS { MAX_COLUMNS } else { 1 });
            let w = (a.width() - GAP * (cols as f32 - 1.0)) / cols as f32;
            for (i, core) in chunk.iter().enumerate() {
                let cx = a.left + i as f32 * (w + GAP);
                draw_core(c, Rect::new(cx, row_y, cx + w, row_y + h), core, perf, s, frac);
            }
            row_y += h + GAP;
        }
    }

    // 底部：整體使用率環、統計數字、規格表
    let by = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, by + (bottom_h - spec_h) / 2.0, &spec);
    let ring_center = Point::new(a.left + 84.0, by + bottom_h / 2.0);
    gfx::ring(c, ring_center, 70.0, 12.0, s.cpu.total / 100.0, theme::P_CORE, -90.0, 360.0, true);
    gfx::text(c, &format!("{:.0}%", s.cpu.total), ring_center.x, ring_center.y - 30.0, 40.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
    gfx::text(c, "整體使用率", ring_center.x, ring_center.y + 20.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);

    let stats_left = a.left + 168.0 + 32.0;
    let stats_w = spec_box.left - 32.0 - stats_left;
    let stats_top = by + (bottom_h - stats_h) / 2.0;
    let cpu = &s.cpu;
    let max_note = |m: Option<f32>| m.map(|v| format!("上限 {}", format::ghz(Some(v)))).unwrap_or_default();
    let temp_item = |label: &str, t: Option<osview_model::TempPair>, color| {
        let item = StatItem::new(label, format::temp1(t.map(|t| t.avg)));
        match t {
            Some(t) => item
                .color(theme::temp_color(t.max, color))
                .glow(Some(with_alpha(theme::temp_color(t.max, color), 0.6)))
                .note(format!("最高 {:.1} °C", t.max)),
            None => item,
        }
    };
    let threads = cpu.threads.map_or_else(|| "—".to_string(), |t| t.to_string());
    let items = [
        StatItem::new("效能核心時脈", format::cluster_clock(cpu.p_cluster_mhz)).note(max_note(topo.p_max_mhz)),
        StatItem::new("節能核心時脈", format::cluster_clock(cpu.e_cluster_mhz)).note(max_note(topo.e_max_mhz)),
        StatItem::new("CPU 功耗", format::watts(cpu.power_w)).note(cpu.power_key.map_or(String::new(), |k| format!("SMC {k}"))),
        StatItem::new("處理程序", cpu.processes.to_string()),
        StatItem::new("執行緒", threads),
        StatItem::new("運作時間", format::uptime(cpu.uptime)),
        temp_item("效能核心溫度", cpu.p_temp, theme::P_CORE),
        temp_item("節能核心溫度", cpu.e_temp, theme::E_CORE),
        StatItem::new("平均負載", format!("{:.2} {:.2} {:.2}", cpu.load_avg[0], cpu.load_avg[1], cpu.load_avg[2])).note("1 / 5 / 15 分鐘"),
    ];
    pagekit::stat_grid(c, stats_left, stats_top, stats_w, 3, 78.0, &items, 24.0);
}

// 畫單一核心卡片：標籤、時脈（有才畫）、使用率與迷你曲線。
fn draw_core(c: &Canvas, r: Rect, core: &CoreInfo, perf: bool, s: &Snapshot, frac: f32) {
    let color = if perf { theme::P_CORE } else { theme::E_CORE };
    let u = s.cpu.per_core.get(core.index).copied().unwrap_or(0.0) / 100.0;
    gfx::card(c, r, 10.0, with_alpha(color, 0.12 + u * 0.55), 4.0 + u * 28.0, with_alpha(color, 0.06 + u * 0.4));

    let top = r.top + 7.0;
    let label = format!("{}{}", if perf { "P" } else { "E" }, core.cluster_index);
    let lw = gfx::text(c, &label, r.left + 9.0, top, 11.0, color, Face::MonoBold, TextAlign::Left);
    let pct = format!("{:.0}%", u * 100.0);
    let pw = gfx::text(c, &pct, r.right - 9.0, top, 12.0, theme::TEXT, Face::Mono, TextAlign::Right);
    // 時脈放在標籤右邊；卡片太窄放不下時不畫
    let mhz = s.cpu.core_mhz.as_ref().and_then(|m| m.get(core.index).copied()).filter(|m| *m > 0.0);
    if let Some(m) = mhz {
        let t = format::ghz(Some(m));
        let x = r.left + 9.0 + lw + 12.0;
        if x + gfx::measure(&t, 11.0, Face::Mono) < r.right - 9.0 - pw - 8.0 {
            gfx::text(c, &t, x, top + 1.0, 11.0, theme::TEXT_DIM, Face::Mono, TextAlign::Left);
        }
    }

    let chart = Rect::new(r.left + 9.0, top + 20.0, r.right - 9.0, r.bottom - 8.0);
    gfx::grid(c, chart, 4, 6);
    gfx::series(c, chart, s.history(&osview_model::keys::cpu_core(core.index)), 100.0, color, frac, SeriesStyle::default());
}

// 規格表各列（晶片、機型、核心數目、時脈上限、快取、記憶體、作業系統）。
fn spec_rows(s: &Snapshot) -> Vec<(String, String)> {
    let si = &s.static_info;
    let t = &si.cpu;
    let mb = |b: u64| if b >= 1024 * 1024 { format!("{} MB", b / 1024 / 1024) } else { format!("{} KB", b / 1024) };
    let cores = if t.efficient_core_count() > 0 {
        format!("{} ({}P + {}E)", t.cores.len(), t.performance_core_count(), t.efficient_core_count())
    } else {
        format!("{}", t.cores.len())
    };
    vec![
        ("晶片".to_string(), t.name.clone()),
        ("機型".to_string(), si.model_name.clone()),
        ("核心數目".to_string(), cores),
        ("效能核心上限".to_string(), format::ghz(t.p_max_mhz)),
        ("節能核心上限".to_string(), format::ghz(t.e_max_mhz)),
        ("L2 快取".to_string(), format!("{} + {}", mb(t.p_l2), mb(t.e_l2))),
        ("統一記憶體".to_string(), format!("{:.0} GB", si.memory_total as f64 / 1024.0 / 1024.0 / 1024.0)),
        ("作業系統".to_string(), format!("macOS {}", si.os_version)),
    ]
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 核心卡片外框亮度直接用當次取樣的使用率時，一秒 5 次的零碎負載讓外框一閃一閃（Windows 版經驗）。
//   平滑由 Dashboard 的 DisplaySmoother 統一做（數字與外框都平滑、曲線維持真實值），這裡不要再自己做一層。
// 2026-12-10 版面依 Jesse 選的設計稿 docs/mockups/01-classic.html：效能核心一排寬卡、節能核心一排窄卡，
//   卡上原本放溫度的位置改放各核時脈（SMC 的溫度感測器對不到個別核心）。
// #endregion
