//! GPU 頁：Apple 晶片內建 GPU 的四張曲線（整體、繪製、Tiler、時脈，2×2）、使用中記憶體曲線、
//! 溫度弧形儀表（讀不到溫度時改成使用率環）、統計數字與規格表。從 Windows Rust 版的 GpuPage 移植；
//! Mac 沒有 3D／Copy／影片編解碼這種引擎分類，也沒有專用顯示記憶體。

use osview_model::{keys, GpuSample, Snapshot};
use skia_safe::{Canvas, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 【行為】GPU 的簡短描述，例如「Apple M4　10 核」；讀不到核心數時只寫晶片名。側欄與頁首共用。
pub fn chip_text(s: &Snapshot) -> String {
    match s.static_info.gpu_cores {
        Some(n) => format!("{}　{} 核", s.static_info.cpu.name, n),
        None => s.static_info.cpu.name.clone(),
    }
}

/// 【行為】畫 GPU 整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, gpu: &GpuSample, frac: f32) {
    let color = theme::GPU;
    let si = &s.static_info;
    let y = pagekit::header(c, a, "GPU", &chip_text(s));
    let dash = || "—".to_string();
    let spec: Vec<(String, String)> = vec![
        ("晶片".to_string(), si.cpu.name.clone()),
        ("GPU 核心".to_string(), si.gpu_cores.map_or_else(dash, |n| n.to_string())),
        ("時脈上限".to_string(), si.gpu_max_mhz.map_or_else(dash, |m| format!("{m:.0} MHz"))),
        ("記憶體".to_string(), "與 CPU 共用統一記憶體".to_string()),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let gauge_size = 150.0;
    let bottom_h = f32::max(gauge_size, spec_h);
    let mem_h = 56.0;
    let mem_top = a.bottom - bottom_h - 22.0 - mem_h - 22.0;
    let eng_avail = mem_top - 16.0 - y - 2.0 * 22.0 - 12.0;
    let eng_h = eng_avail / 2.0;

    // 四張曲線 2×2：整體、繪製、Tiler、時脈
    let max_mhz = si.gpu_max_mhz.unwrap_or(1600.0);
    let charts: [(&str, String, &str, f32, f32); 4] = [
        ("整體使用率", format!("{:.0}%", gpu.usage), keys::GPU_USAGE, 100.0, gpu.usage / 100.0),
        ("繪製（Renderer，只算畫圖）", format!("{:.0}%", gpu.renderer), keys::GPU_RENDERER, 100.0, gpu.renderer / 100.0),
        ("Tiler（切塊，只算畫圖）", format!("{:.0}%", gpu.tiler), keys::GPU_TILER, 100.0, gpu.tiler / 100.0),
        ("時脈", gpu.mhz.map_or_else(dash, |m| format!("{m:.0} MHz")), keys::GPU_FREQ, max_mhz, gpu.mhz.unwrap_or(0.0) / max_mhz),
    ];
    let gap = 14.0;
    let col_w = (a.width() - gap) / 2.0;
    for (i, (label, value, key, max, k)) in charts.iter().enumerate() {
        let ex = a.left + (i % 2) as f32 * (col_w + gap);
        let ey = y + (i / 2) as f32 * (22.0 + eng_h + 12.0);
        gfx::label(c, label, ex, ey, 12.0, theme::TEXT_DIM);
        gfx::text(c, value, ex + col_w, ey, 12.0, theme::TEXT, Face::Mono, TextAlign::Right);
        let inner = pagekit::chart_card(c, Rect::new(ex, ey + 22.0, ex + col_w, ey + 22.0 + eng_h), color, *k, 4, 10, 10.0);
        let style = if i == 3 { SeriesStyle { fill: false, ..SeriesStyle::default() } } else { SeriesStyle::default() };
        gfx::series(c, inner, s.history(key), *max, color, frac, style);
    }

    // 使用中記憶體曲線：刻度跟著峰值走（至少 1 GB），不然在 24 GB 的刻度上只是一條貼底的線
    let mem_hist = s.history(keys::GPU_MEMORY);
    let peak = mem_hist.map_or(0.0, |h| h.iter().filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64)));
    let scale = format::nice_max(peak.max(gpu.memory_used as f64) * 1.2, 1024.0 * 1024.0 * 1024.0);
    pagekit::label_row(c, a.left, a.right, mem_top, "GPU 使用中記憶體", &format::bytes(scale as u64));
    let inner = pagekit::chart_card(c, Rect::new(a.left, mem_top + 22.0, a.right, mem_top + 22.0 + mem_h), color, 0.0, 2, 10, 8.0);
    gfx::series(c, inner, mem_hist, scale as f32, color, frac, SeriesStyle { glow: false, ..SeriesStyle::default() });

    // 底部：儀表、統計、規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let center = Point::new(a.left + gauge_size / 2.0, bottom_top + bottom_h / 2.0);
    if let Some(t) = gpu.temp {
        let tc = theme::temp_color(t.max, color);
        gfx::ring(c, center, 62.0, 11.0, t.avg / 100.0, tc, 135.0, 270.0, true);
        gfx::text(c, &format!("{:.0} °C", t.avg), center.x, center.y - 22.0, 30.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
        gfx::text(c, "GPU 溫度", center.x, center.y + 16.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);
    } else {
        gfx::ring(c, center, 62.0, 11.0, gpu.usage / 100.0, color, -90.0, 360.0, true);
        gfx::text(c, &format!("{:.0}%", gpu.usage), center.x, center.y - 22.0, 30.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
        gfx::text(c, "使用率", center.x, center.y + 16.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);
    }

    let stats_left = a.left + gauge_size + 28.0;
    let temp_note = gpu.temp.map(|t| format!("最高 {:.1} °C", t.max)).unwrap_or_default();
    let stats = [
        StatItem::new("使用率", format!("{:.0}%", gpu.usage)).glow(Some(with_alpha(color, 0.5))),
        StatItem::new("時脈", gpu.mhz.map_or_else(dash, |m| format!("{m:.0} MHz"))),
        StatItem::new("功耗", format::watts(gpu.power_w)),
        StatItem::new("使用中記憶體", format::bytes(gpu.memory_used)).note(format!("已配置 {}", format::bytes(gpu.memory_alloc))),
        StatItem::new("溫度", format::temp1(gpu.temp.map(|t| t.avg))).note(temp_note),
    ];
    pagekit::stat_grid(c, stats_left, bottom_top + (bottom_h - 140.0) / 2.0, spec_box.left - 28.0 - stats_left, 3, 74.0, &stats, 22.0);
}
