//! 功耗與散熱頁（Mac 版新增）：功耗曲線（整機實線、CPU 與 GPU 虛線）、溫度曲線（效能核心、節能核心、GPU）、
//! 風扇轉速曲線、風扇儀表、統計數字與規格表。全部資料來自每秒更新一次的感測器（SMC 與 IOReport）。

use osview_model::{keys, Snapshot, ThermalState};
use skia_safe::{Canvas, Color, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

const TEMP_MAX: f32 = 110.0;

/// 【行為】系統熱狀態的顯示名稱：正常、偏熱、嚴重、危急。
pub fn thermal_name(t: ThermalState) -> &'static str {
    match t { ThermalState::Nominal => "正常", ThermalState::Fair => "偏熱", ThermalState::Serious => "嚴重", ThermalState::Critical => "危急" }
}

/// 【行為】熱狀態的代表色：正常綠、偏熱黃、嚴重與危急紅。CPU 頁的警示與側欄也用它。
pub fn thermal_color(t: ThermalState) -> Color {
    match t { ThermalState::Nominal => theme::DISK, ThermalState::Fair => theme::WARN, _ => theme::DANGER }
}

/// 【行為】功耗曲線的刻度上限（瓦）：整條歷史峰值往上取 1、2、5 的整數，最少 10 W。側欄迷你圖也用它。
pub fn watt_scale(history: Option<&[f32]>) -> f32 {
    let peak = history.map_or(0.0, |h| h.iter().filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64)));
    format::nice_max(peak * 1.1, 10.0) as f32
}

/// 【行為】畫功耗與散熱整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, frac: f32) {
    let p = &s.power;
    let y = pagekit::header(c, a, "功耗與散熱", &s.static_info.model_name);
    let fan_range = match (p.fan_min, p.fan_max) {
        (Some(lo), Some(hi)) => format!("{lo:.0}–{hi:.0} rpm"),
        _ => "無風扇".to_string(),
    };
    let spec: Vec<(String, String)> = vec![
        ("系統熱狀態".to_string(), thermal_name(p.thermal).to_string()),
        ("風扇範圍".to_string(), fan_range),
        ("記憶體溫度".to_string(), format::temp1(p.memory_temp.map(|t| t.avg))),
        ("SSD 溫度".to_string(), format::temp1(s.disks.iter().find(|d| d.internal).and_then(|d| d.temp))),
        ("CPU 功耗來源".to_string(), s.cpu.power_key.map_or("—".to_string(), |k| format!("SMC {k}（估計值）"))),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let gauge_size = 150.0;
    let bottom_h = f32::max(gauge_size, spec_h);
    let fan_h = 56.0;
    let charts_bottom = a.bottom - bottom_h - 22.0 - fan_h - 22.0 - 18.0;
    let avail = charts_bottom - y - 22.0 - 18.0 - 22.0;
    let h1 = avail * 0.5;
    let h2 = avail - h1;

    // 功耗
    let sys_hist = s.history(keys::POWER_SYSTEM);
    let wmax = watt_scale(sys_hist);
    let mut lx = a.left + gfx::label(c, &format!("功耗（過去 {}）", format::window(s.window_seconds)), a.left, y, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, y, theme::POWER, "整機", 12.0);
    lx = pagekit::legend(c, lx, y, theme::P_CORE, "CPU（虛線）", 12.0);
    pagekit::legend(c, lx, y, theme::GPU, "GPU（虛線）", 12.0);
    gfx::text(c, &format!("{wmax:.0} W"), a.right, y, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let k = p.system_w.unwrap_or(0.0) / wmax;
    let inner = pagekit::chart_card(c, Rect::new(a.left, y + 22.0, a.right, y + 22.0 + h1), theme::POWER, k, 4, 10, 10.0);
    gfx::series(c, inner, sys_hist, wmax, theme::POWER, frac, SeriesStyle::default());
    let dashed = SeriesStyle { fill: false, glow: false, dashed: true, ..SeriesStyle::default() };
    gfx::series(c, inner, s.history(keys::POWER_CPU), wmax, theme::P_CORE, frac, dashed);
    gfx::series(c, inner, s.history(keys::POWER_GPU), wmax, theme::GPU, frac, dashed);

    // 溫度
    let ty = y + 22.0 + h1 + 18.0;
    let mut lx = a.left + gfx::label(c, "溫度（平均）", a.left, ty, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, ty, theme::P_CORE, "效能核心", 12.0);
    lx = pagekit::legend(c, lx, ty, theme::E_CORE, "節能核心", 12.0);
    pagekit::legend(c, lx, ty, theme::GPU, "GPU", 12.0);
    gfx::text(c, &format!("{TEMP_MAX:.0} °C"), a.right, ty, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let hot = s.cpu.p_temp.map_or(0.0, |t| t.max);
    let inner = pagekit::chart_card(c, Rect::new(a.left, ty + 22.0, a.right, ty + 22.0 + h2), theme::temp_color(hot, theme::POWER), hot / TEMP_MAX * 0.6, 4, 10, 10.0);
    let line = SeriesStyle { fill: false, ..SeriesStyle::default() };
    gfx::series(c, inner, s.history(keys::TEMP_P), TEMP_MAX, theme::P_CORE, frac, line);
    gfx::series(c, inner, s.history(keys::TEMP_E), TEMP_MAX, theme::E_CORE, frac, line);
    gfx::series(c, inner, s.history(keys::TEMP_GPU), TEMP_MAX, theme::GPU, frac, line);

    // 風扇
    let fy = ty + 22.0 + h2 + 18.0;
    let fmax = p.fan_max.unwrap_or(5000.0);
    pagekit::label_row(c, a.left, a.right, fy, "風扇轉速", &format!("{fmax:.0} rpm"));
    let inner = pagekit::chart_card(c, Rect::new(a.left, fy + 22.0, a.right, fy + 22.0 + fan_h), theme::POWER, 0.0, 2, 10, 8.0);
    gfx::series(c, inner, s.history(keys::FAN), fmax, theme::POWER, frac, SeriesStyle { glow: false, ..SeriesStyle::default() });

    // 底部：整機功耗儀表、統計、規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let center = Point::new(a.left + gauge_size / 2.0, bottom_top + bottom_h / 2.0);
    gfx::ring(c, center, 62.0, 11.0, k, theme::POWER, 135.0, 270.0, true);
    gfx::text(c, &format::watts(p.system_w), center.x, center.y - 22.0, 30.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
    gfx::text(c, "整機功耗", center.x, center.y + 16.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);

    let stats_left = a.left + gauge_size + 28.0;
    let tc = thermal_color(p.thermal);
    let fan_note = match (p.fan_rpm, p.fan_max) {
        (Some(r), Some(hi)) if hi > 0.0 => format!("最高轉速的 {:.0}%", r / hi * 100.0),
        _ => String::new(),
    };
    let stats = [
        StatItem::new("整機功耗", format::watts(p.system_w)).glow(Some(with_alpha(theme::POWER, 0.5))),
        StatItem::new("CPU 功耗", format::watts(s.cpu.power_w)).note(s.cpu.power_key.map_or(String::new(), |k| format!("估計值（SMC {k}）"))),
        StatItem::new("GPU 功耗", format::watts(s.gpu.as_ref().and_then(|g| g.power_w))),
        StatItem::new("風扇", format::rpm(p.fan_rpm)).note(fan_note),
        StatItem::new("效能核心溫度", format::temp1(s.cpu.p_temp.map(|t| t.avg))).note(s.cpu.p_temp.map(|t| format!("最高 {:.1} °C", t.max)).unwrap_or_default()),
        StatItem::new("熱狀態", thermal_name(p.thermal)).color(tc),
    ];
    pagekit::stat_grid(c, stats_left, bottom_top + (bottom_h - 148.0) / 2.0, spec_box.left - 28.0 - stats_left, 3, 78.0, &stats, 22.0);
}
