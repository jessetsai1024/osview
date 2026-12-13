//! 記憶體頻寬頁：DRAM 讀寫總量曲線（讀、寫虛線）、主要單元的流量曲線、「誰在吃頻寬」橫條、統計數字與規格表。
//! 資料來自 PMP 的頻寬計數器（私有），每秒更新一次。

use osview_model::{keys, BandwidthSample, BandwidthUnit, Snapshot};
use skia_safe::{Canvas, Color, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 單元曲線圖固定畫這幾個（有資料時），依序：CPU 節能核心、效能核心、GPU、Neural Engine。
const MAIN_UNITS: [&str; 4] = ["EACC0", "PACC0", "AGX", "ANE0"];
/// 橫條最多列幾個單元。
const BAR_ROWS: usize = 6;

/// 【行為】PMP 單元名的中文名稱：EACC／PACC（CPU 叢集，第 0 個以外加編號）、AGX（GPU）、ANE（Neural Engine）、
///   ANS（SSD 控制器）；其他沒驗證過的單元照原名顯示。
pub fn unit_label(name: &str) -> String {
    let cluster = |prefix: &str, label: &str| -> Option<String> {
        let n: usize = name.strip_prefix(prefix)?.parse().ok()?;
        Some(if n == 0 { label.to_string() } else { format!("{label} {n}") })
    };
    cluster("EACC", "CPU 節能核心")
        .or_else(|| cluster("PACC", "CPU 效能核心"))
        .or_else(|| cluster("ANE", "Neural Engine"))
        .unwrap_or_else(|| match name {
            "AGX" => "GPU".to_string(),
            "ANS" => "SSD 控制器".to_string(),
            _ => name.to_string(),
        })
}

/// 【行為】單元的代表色：節能核心橘、效能核心藍、GPU 綠、Neural Engine 青、SSD 淺綠，其他用記憶體紫。
pub fn unit_color(name: &str) -> Color {
    if name.starts_with("EACC") {
        theme::E_CORE
    } else if name.starts_with("PACC") {
        theme::P_CORE
    } else if name.starts_with("ANE") {
        theme::NPU
    } else {
        match name { "AGX" => theme::GPU, "ANS" => theme::DISK, _ => theme::MEMORY }
    }
}

/// DRAM 總量（與讀、寫）計數器的最小一檔（GB/s）。
const TOTAL_STEP: f32 = 4.0;
/// 單元計數器的最小一檔（GB/s）。
const UNIT_STEP: f32 = 1.0;

/// 【行為】頻寬字樣：碰到刻度上限時前面加「≥」，低於最小一檔 step 時顯示「< step GB/s」（計數器沒有零流量檔，這麼低的數字不準）。
pub fn value_text(gbps: f32, clipped: bool, step: f32) -> String {
    if clipped {
        format!("≥ {}", format::gbps(gbps))
    } else if gbps < step {
        format!("< {step:.0} GB/s")
    } else {
        format::gbps(gbps)
    }
}

/// 【行為】頻寬曲線的刻度上限（GB/s）：整條歷史峰值往上取 1、2、5 的整數，最少 minimum。側欄迷你圖也用它。
pub fn scale(histories: &[Option<&[f32]>], minimum: f64) -> f32 {
    let peak = histories.iter().flatten().flat_map(|h| h.iter()).filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64));
    format::nice_max(peak * 1.1, minimum) as f32
}

/// 【行為】畫記憶體頻寬整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, b: &BandwidthSample, frac: f32) {
    let y = pagekit::header(c, a, "記憶體頻寬", &format!("{}　·　每秒更新", s.static_info.cpu.name));

    let spec: Vec<(String, String)> = vec![
        ("資料來源".to_string(), "PMP 頻寬計數器（私有）".to_string()),
        ("總量".to_string(), "記憶體控制器讀寫 DRAM".to_string()),
        ("各單元".to_string(), "送進晶片匯流排的流量".to_string()),
        ("刻度上限".to_string(), "總量 128、單元 32 GB/s".to_string()),
        ("最小刻度".to_string(), "總量 4、單元 1 GB/s".to_string()),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = f32::max(BAR_ROWS as f32 * 24.0 + 24.0, spec_h);
    let charts_bottom = a.bottom - bottom_h - 22.0;
    let avail = charts_bottom - y - 22.0 - 18.0 - 22.0;
    let h1 = avail * 0.55;
    let h2 = avail - h1;

    // 總量
    let total = s.history(keys::BW_TOTAL);
    let tmax = scale(&[total], 10.0);
    let mut lx = a.left + gfx::label(c, &format!("DRAM 讀寫總量（過去 {}）", format::window(s.window_seconds)), a.left, y, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, y, theme::MEMORY, "總量", 12.0);
    lx = pagekit::legend(c, lx, y, theme::P_CORE, "讀取（虛線）", 12.0);
    pagekit::legend(c, lx, y, theme::E_CORE, "寫入（虛線）", 12.0);
    gfx::text(c, &format!("{tmax:.0} GB/s"), a.right, y, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let inner = pagekit::chart_card(c, Rect::new(a.left, y + 22.0, a.right, y + 22.0 + h1), theme::MEMORY, b.total_gbps / tmax, 4, 10, 10.0);
    gfx::series(c, inner, total, tmax, theme::MEMORY, frac, SeriesStyle::default());
    let dashed = SeriesStyle { fill: false, glow: false, dashed: true, ..SeriesStyle::default() };
    gfx::series(c, inner, s.history(keys::BW_READ), tmax, theme::P_CORE, frac, dashed);
    gfx::series(c, inner, s.history(keys::BW_WRITE), tmax, theme::E_CORE, frac, dashed);

    // 主要單元
    let uy = y + 22.0 + h1 + 18.0;
    let mains: Vec<&BandwidthUnit> = MAIN_UNITS.iter().filter_map(|n| b.units.iter().find(|u| u.name == *n)).collect();
    let keys: Vec<String> = mains.iter().map(|u| keys::bw_unit(&u.name)).collect();
    let hists: Vec<Option<&[f32]>> = keys.iter().map(|k| s.history(k)).collect();
    let umax = scale(&hists, 5.0);
    let mut lx = a.left + gfx::label(c, "各單元送出的流量", a.left, uy, 12.0, theme::TEXT_DIM) + 18.0;
    for u in &mains {
        lx = pagekit::legend(c, lx, uy, unit_color(&u.name), &unit_label(&u.name), 12.0);
    }
    gfx::text(c, &format!("{umax:.0} GB/s"), a.right, uy, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let inner = pagekit::chart_card(c, Rect::new(a.left, uy + 22.0, a.right, uy + 22.0 + h2), theme::MEMORY, 0.0, 4, 10, 10.0);
    let line = SeriesStyle { fill: false, ..SeriesStyle::default() };
    for (u, h) in mains.iter().zip(&hists) {
        gfx::series(c, inner, *h, umax, unit_color(&u.name), frac, line);
    }

    // 底部：統計、誰在吃頻寬、規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let stats_w = 170.0;
    let stats = [
        StatItem::new("DRAM 總量", value_text(b.total_gbps, b.total_clipped, TOTAL_STEP)).glow(Some(with_alpha(theme::MEMORY, 0.5))),
        StatItem::new("讀取", b.read_gbps.map_or("—".to_string(), |v| value_text(v, false, TOTAL_STEP))),
        StatItem::new("寫入", b.write_gbps.map_or("—".to_string(), |v| value_text(v, false, TOTAL_STEP))),
    ];
    pagekit::stat_grid(c, a.left, bottom_top, stats_w, 1, bottom_h / 3.0, &stats, 22.0);

    let bx = a.left + stats_w + 24.0;
    let bw = spec_box.left - 32.0 - bx;
    gfx::label(c, "誰在吃頻寬（各單元，讀＋寫）", bx, bottom_top, 12.0, theme::TEXT_DIM);
    // 不到 0.01 GB/s 的單元（畫成「0.00」）不列
    let mut ranked: Vec<&BandwidthUnit> = b.units.iter().filter(|u| u.gbps >= 0.005).collect();
    ranked.sort_by(|x, y| y.gbps.total_cmp(&x.gbps));
    let bar_max = format::nice_max(ranked.first().map_or(0.0, |u| u.gbps as f64), 5.0) as f32;
    let label_w = 110.0;
    let value_w = 84.0;
    for (i, u) in ranked.iter().take(BAR_ROWS).enumerate() {
        let ry = bottom_top + 24.0 + i as f32 * 24.0;
        let color = unit_color(&u.name);
        gfx::text(c, &pagekit::ellipsize(&unit_label(&u.name), 12.0, Face::Ui, label_w - 8.0), bx, ry, 12.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);
        let track = Rect::new(bx + label_w, ry + 4.0, bx + bw - value_w, ry + 12.0);
        gfx::fill_round(c, track, 4.0, with_alpha(theme::WHITE, 0.05));
        let k = (u.gbps / bar_max).clamp(0.0, 1.0);
        if k > 0.0 {
            gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * k).max(4.0), track.bottom), 4.0, color);
        }
        let v = value_text(u.gbps, u.clipped, UNIT_STEP);
        gfx::text(c, &v, bx + bw, ry, 12.0, theme::TEXT, gfx::face_for(&v, false), TextAlign::Right);
    }
    if ranked.is_empty() {
        gfx::text(c, "目前沒有單元超過最小刻度", bx, bottom_top + 24.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    }
}
