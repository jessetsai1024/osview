//! GPU 頁：某一張 GPU 的四個引擎曲線（2×2）、專用與共用記憶體曲線、溫度弧形儀表（讀不到溫度時改成使用率環）、
//! 統計數字與驅動程式表。代表色依廠商（NVIDIA 綠、Intel 藍）。對應 C# 版 GpuPage.cs。

use osview_core::{keys, GpuSample, Snapshot};
use skia_safe::{Canvas, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

// 專用記憶體小於這個量（內顯從系統記憶體切出的一小塊）就不畫專用記憶體圖，同工作管理員的內顯頁
const MIN_DEDICATED: u64 = 512 * 1024 * 1024;

/// 【行為】畫 gpu 這張卡的整頁；frac 給曲線平滑捲動用。
///   靜態資訊裡找不到這張卡（編號對不上）時什麼都不畫；C# 版在這種情況會丟例外。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, gpu: &GpuSample, frac: f32) {
    let Some(info) = s.static_info.gpus.iter().find(|g| g.index == gpu.index) else { return };
    let color = theme::gpu_color(&gpu.name);
    let y = pagekit::header(c, a, &format!("GPU {}", gpu.index), &gpu.name);
    let drv = s.static_info.details.get().and_then(|d| d.drivers.get(&gpu.name));
    let has_dedicated = info.dedicated_total >= MIN_DEDICATED;

    let dash = || "—".to_string();
    let spec: Vec<(String, String)> = vec![
        ("驅動程式版本".to_string(), drv.and_then(|d| d.version.clone()).unwrap_or_else(dash)),
        ("驅動程式日期".to_string(), drv.and_then(|d| d.date.clone()).unwrap_or_else(dash)),
        ("DirectX 版本".to_string(), "12".to_string()),
        ("實體位置".to_string(), drv.and_then(|d| d.location.clone()).unwrap_or_else(dash)),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let gauge_size = 150.0;
    let bottom_h = f32::max(gauge_size, spec_h);
    let mem_h = 56.0;
    let mem_top = a.bottom - bottom_h - 22.0 - mem_h - 22.0;
    let eng_avail = mem_top - 16.0 - y - 2.0 * 22.0 - 12.0;
    let eng_h = eng_avail / 2.0;

    // 引擎 2×2
    let gap = 14.0;
    let col_w = (a.width() - gap) / 2.0;
    for (i, e) in gpu.engines.iter().enumerate().take(4) {
        let ex = a.left + (i % 2) as f32 * (col_w + gap);
        let ey = y + (i / 2) as f32 * (22.0 + eng_h + 12.0);
        gfx::label(c, &engine_name(&e.engine_type), ex, ey, 12.0, theme::TEXT_DIM);
        gfx::text(c, &format!("{:.0}%", e.usage), ex + col_w, ey, 12.0, theme::TEXT, Face::Mono, TextAlign::Right);
        let inner = pagekit::chart_card(c, Rect::new(ex, ey + 22.0, ex + col_w, ey + 22.0 + eng_h), color, e.usage / 100.0, 4, 10, 10.0);
        gfx::series(c, inner, s.history(&keys::gpu_engine(gpu.index, &e.engine_type)), 100.0, color, frac, SeriesStyle::default());
    }

    // 記憶體曲線
    let mut mems: Vec<(&str, u64, String)> = Vec::new();
    if has_dedicated {
        mems.push(("專用 GPU 記憶體使用量", info.dedicated_total, keys::gpu_dedicated(gpu.index)));
    }
    mems.push(("共用 GPU 記憶體使用量", info.shared_total, keys::gpu_shared(gpu.index)));
    let mw = (a.width() - gap * (mems.len() - 1) as f32) / mems.len() as f32;
    for (i, (label, total, key)) in mems.iter().enumerate() {
        let mx = a.left + i as f32 * (mw + gap);
        pagekit::label_row(c, mx, mx + mw, mem_top, label, &format::bytes(*total));
        let inner = pagekit::chart_card(c, Rect::new(mx, mem_top + 22.0, mx + mw, mem_top + 22.0 + mem_h), color, 0.0, 2, 10, 8.0);
        gfx::series(c, inner, s.history(key), *total as f32, color, frac, SeriesStyle { glow: false, ..SeriesStyle::default() });
    }

    // 底部：儀表、統計、規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let center = Point::new(a.left + gauge_size / 2.0, bottom_top + bottom_h / 2.0);
    if let Some(t) = gpu.temp {
        let tc = theme::temp_color(t, color);
        gfx::ring(c, center, 62.0, 11.0, t / 100.0, tc, 135.0, 270.0, true);
        gfx::text(c, &format!("{:.0} °C", t), center.x, center.y - 22.0, 30.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
        gfx::text(c, "GPU 溫度", center.x, center.y + 16.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);
    } else {
        gfx::ring(c, center, 62.0, 11.0, gpu.usage / 100.0, color, -90.0, 360.0, true);
        gfx::text(c, &format!("{:.0}%", gpu.usage), center.x, center.y - 22.0, 30.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
        gfx::text(c, "使用率", center.x, center.y + 16.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);
    }

    let stats_left = a.left + gauge_size + 28.0;
    let stats = [
        StatItem::new("使用率", format!("{:.0}%", gpu.usage)).glow(Some(with_alpha(color, 0.5))),
        if has_dedicated {
            StatItem::new("專用 GPU 記憶體", format!("{} / {} GB", format::gb(gpu.dedicated_used), format::gb(info.dedicated_total)))
        } else {
            StatItem::new("GPU 溫度", format::temp(gpu.temp))
        },
        StatItem::new("共用 GPU 記憶體", format!("{} / {} GB", format::gb(gpu.shared_used), format::gb(info.shared_total))),
        StatItem::new("GPU 記憶體", format!("{} GB", format::gb(gpu.dedicated_used + gpu.shared_used))),
    ];
    pagekit::stat_grid(c, stats_left, bottom_top + (bottom_h - 112.0) / 2.0, spec_box.left - 28.0 - stats_left, 2, 62.0, &stats, 22.0);
}

/// 【行為】PDH 引擎種類轉顯示名稱，例如 VideoDecode 轉成「Video Decode」；其他種類原樣回傳。
pub fn engine_name(engine_type: &str) -> String {
    match engine_type {
        "VideoEncode" => "Video Encode",
        "VideoDecode" => "Video Decode",
        "VideoProcessing" => "Video Processing",
        other => other,
    }
    .to_string()
}
