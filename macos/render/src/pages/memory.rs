//! 記憶體頁：使用量曲線、記憶體壓力曲線（依壓力等級變色）、記憶體組成長條（App／系統鎖定／壓縮／快取檔案／可用）、
//! 統計數字與規格表。分類與「活動監視器」相同。從 Windows Rust 版的 MemoryPage 移植。

use osview_model::{keys, MemoryPressure, MemorySample, Snapshot};
use skia_safe::gradient::{shaders, Colors, Gradient, Interpolation};
use skia_safe::{Canvas, ClipOp, Color, Color4f, Paint, PaintStyle, Rect, TileMode};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

const APP_TOP: Color = Color::from_rgb(0xc6, 0xa6, 0xff);
const APP_BOTTOM: Color = Color::from_rgb(0x8f, 0x63, 0xf0);
const WIRED: Color = Color::from_rgb(0xff, 0xb3, 0x47);
const COMPRESSED: Color = Color::from_rgb(0xff, 0x7e, 0xb6);
const PRESSURE_OK: Color = Color::from_rgb(0x7e, 0xe7, 0x87);

/// 【行為】記憶體壓力等級的顯示名稱：正常、警告、嚴重。
pub fn pressure_name(p: MemoryPressure) -> &'static str {
    match p { MemoryPressure::Normal => "正常", MemoryPressure::Warning => "警告", MemoryPressure::Critical => "嚴重" }
}

/// 【行為】記憶體壓力等級的代表色：正常綠、警告黃、嚴重紅（同活動監視器）。
pub fn pressure_color(p: MemoryPressure) -> Color {
    match p { MemoryPressure::Normal => PRESSURE_OK, MemoryPressure::Warning => theme::WARN, MemoryPressure::Critical => theme::DANGER }
}

/// 【行為】在 a 內畫整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, frac: f32) {
    let m = &s.memory;
    let y = pagekit::header(c, a, "記憶體", &format!("{:.0} GB 統一記憶體", m.total as f64 / 1024.0 / 1024.0 / 1024.0));

    let swap = if m.swap_total > 0 { format!("{} / {}", format::bytes(m.swap_used), format::bytes(m.swap_total)) } else { format::bytes(m.swap_used) };
    let spec: Vec<(String, String)> = vec![
        ("記憶體總量".to_string(), format::bytes(m.total)),
        ("類型".to_string(), "統一記憶體".to_string()),
        ("記憶體壓力".to_string(), pressure_name(m.pressure).to_string()),
        ("置換空間".to_string(), swap),
        ("記憶體溫度".to_string(), format::temp1(s.power.memory_temp.map(|t| t.avg))),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = (2.0 * 52.0 + 14.0f32).max(spec_h);
    let comp_h = 96.0;
    let pressure_h = 56.0;
    let swap_h = 70.0;
    let chart_bottom = a.bottom - bottom_h - 24.0 - comp_h - 18.0 - pressure_h - 22.0 - 18.0 - swap_h - 22.0 - 18.0;

    // 使用量曲線
    let cy = pagekit::label_row(c, a.left, a.right, y, &format!("記憶體使用量（過去 {}）", format::window(s.window_seconds)), &format::bytes(m.total));
    let card = Rect::new(a.left, cy, a.right, chart_bottom);
    let inner = pagekit::chart_card(c, card, theme::MEMORY, m.percent() / 100.0, 4, 10, 10.0);
    gfx::series(c, inner, s.history(keys::MEMORY_PERCENT), 100.0, theme::MEMORY, frac, SeriesStyle::default());

    // 置換活動：壓縮、解壓縮、Swap 寫出／讀回（位元組/秒）；平常幾乎是 0，記憶體不夠時會先看到壓縮、再看到 Swap
    let sy = chart_bottom + 18.0;
    let rates = [
        (keys::MEMORY_COMPRESS, COMPRESSED, "壓縮", m.compress_bps),
        (keys::MEMORY_DECOMPRESS, theme::MEMORY, "解壓縮", m.decompress_bps),
        (keys::MEMORY_SWAPOUT, theme::DANGER, "Swap 寫出", m.swapout_bps),
        (keys::MEMORY_SWAPIN, theme::WARN, "Swap 讀回", m.swapin_bps),
    ];
    let peak = rates.iter().filter_map(|r| s.history(r.0)).flat_map(|h| h.iter()).filter(|v| !v.is_nan()).fold(0.0f64, |acc, &v| acc.max(v as f64));
    let smax = format::nice_max(peak * 1.1, 1024.0 * 1024.0) as f32;
    let mut lx = a.left + gfx::label(c, "置換活動", a.left, sy, 12.0, theme::TEXT_DIM) + 18.0;
    for (_, color, name, v) in &rates {
        lx = pagekit::legend(c, lx, sy, *color, &format!("{name} {}", format::rate(*v)), 12.0);
    }
    gfx::text(c, &format::rate(smax as f64), a.right, sy, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let busy = rates.iter().map(|r| r.3).fold(0.0f64, f64::max);
    let inner = pagekit::chart_card(c, Rect::new(a.left, sy + 22.0, a.right, sy + 22.0 + swap_h), COMPRESSED, (busy / smax as f64).min(1.0) as f32 * 0.6, 2, 10, 8.0);
    for (key, color, _, _) in &rates {
        gfx::series(c, inner, s.history(key), smax, *color, frac, SeriesStyle { fill: false, glow: false, ..SeriesStyle::default() });
    }

    // 記憶體壓力曲線：顏色跟著目前等級
    let pc = pressure_color(m.pressure);
    let py = pagekit::label_row(c, a.left, a.right, sy + 22.0 + swap_h + 18.0, "記憶體壓力", pressure_name(m.pressure));
    let inner = pagekit::chart_card(c, Rect::new(a.left, py, a.right, py + pressure_h), pc, 0.0, 2, 10, 8.0);
    gfx::series(c, inner, s.history(keys::MEMORY_PRESSURE), 100.0, pc, frac, SeriesStyle { glow: false, ..SeriesStyle::default() });

    // 組成長條
    let by = py + pressure_h + 18.0;
    gfx::label(c, "記憶體組成", a.left, by, 12.0, theme::TEXT_DIM);
    let bar = Rect::new(a.left, by + 22.0, a.right, by + 22.0 + 38.0);
    draw_composition(c, bar, m);
    let mut lx = a.left;
    let ly = bar.bottom + 12.0;
    lx = pagekit::legend(c, lx, ly, theme::MEMORY, &format!("App 記憶體 {}", format::bytes(m.app)), 12.0);
    lx = pagekit::legend(c, lx, ly, WIRED, &format!("系統鎖定 {}", format::bytes(m.wired)), 12.0);
    lx = pagekit::legend(c, lx, ly, COMPRESSED, &format!("壓縮 {}", format::bytes(m.compressed)), 12.0);
    lx = pagekit::legend(c, lx, ly, with_alpha(theme::MEMORY, 0.4), &format!("快取檔案 {}", format::bytes(m.cached_files)), 12.0);
    pagekit::legend(c, lx, ly, with_alpha(theme::WHITE, 0.15), &format!("可用 {}", format::bytes(m.free)), 12.0);

    // 底部統計與規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let items = [
        StatItem::new("已使用", format!("{} / {} GB", format::gb(m.used()), format::gb(m.total))).glow(Some(with_alpha(theme::MEMORY, 0.6))),
        StatItem::new("App 記憶體", format::bytes(m.app)),
        StatItem::new("系統鎖定", format::bytes(m.wired)),
        StatItem::new("壓縮", format::bytes(m.compressed)),
        StatItem::new("快取檔案", format::bytes(m.cached_files)),
        StatItem::new("記憶體壓力", pressure_name(m.pressure)).color(pc),
    ];
    pagekit::stat_grid(c, a.left, bottom_top + (bottom_h - 118.0) / 2.0, spec_box.left - 32.0 - a.left, 3, 66.0, &items, 24.0);
}

// 畫記憶體組成長條：App（漸層加光暈）、系統鎖定、壓縮、快取檔案（淡紫底加斜線），可用的部分留空。
fn draw_composition(c: &Canvas, bar: Rect, m: &MemorySample) {
    gfx::fill_round(c, bar, 8.0, theme::CARD_FILL);
    let total = m.total.max(1) as f64;
    let w = |b: u64| (bar.width() as f64 * b as f64 / total) as f32;

    c.save();
    gfx::clip_round(c, bar, 8.0);

    let r_app = Rect::new(bar.left, bar.top, bar.left + w(m.app), bar.bottom);
    if gfx::glow_enabled() {
        let mut glow = Paint::default();
        glow.set_color(with_alpha(theme::MEMORY, 0.7));
        glow.set_mask_filter(gfx::blur(8.0));
        glow.set_anti_alias(true);
        c.draw_rect(r_app, &glow);
    }
    let colors = [Color4f::from(APP_TOP), Color4f::from(APP_BOTTOM)];
    let grad = Gradient::new(Colors::new(&colors, None, TileMode::Clamp, None), Interpolation::default());
    if let Some(shader) = shaders::linear_gradient(((0.0, bar.top), (0.0, bar.bottom)), &grad, None) {
        let mut p = Paint::default();
        p.set_shader(shader);
        p.set_anti_alias(true);
        c.draw_rect(r_app, &p);
    }

    let mut x = r_app.right;
    for (bytes, color) in [(m.wired, WIRED), (m.compressed, COMPRESSED)] {
        let r = Rect::new(x, bar.top, x + w(bytes), bar.bottom);
        let mut p = Paint::default();
        p.set_color(color);
        c.draw_rect(r, &p);
        x = r.right;
    }

    // 快取檔案：淡紫底加斜線，表示「隨時可收回」
    let r_cache = Rect::new(x, bar.top, (x + w(m.cached_files)).min(bar.right), bar.bottom);
    let mut p = Paint::default();
    p.set_color(with_alpha(theme::MEMORY, 0.18));
    c.draw_rect(r_cache, &p);
    c.save();
    c.clip_rect(r_cache, ClipOp::Intersect, false);
    let mut hatch = Paint::default();
    hatch.set_color(with_alpha(theme::MEMORY, 0.35));
    hatch.set_style(PaintStyle::Stroke);
    hatch.set_stroke_width(4.0);
    hatch.set_anti_alias(true);
    let mut hx = r_cache.left - bar.height();
    while hx < r_cache.right {
        c.draw_line((hx, bar.bottom), (hx + bar.height(), bar.top), &hatch);
        hx += 12.0;
    }
    c.restore();

    c.restore();
    gfx::stroke_round(c, bar, 8.0, with_alpha(theme::MEMORY, 0.4), 1.0);
}
