//! NPU 頁：使用率曲線（閒置時中央顯示一顆會呼吸的提示）、共用記憶體曲線、統計數字與規格表。
//! 對應 C# 版 NpuPage.cs。

use osview_core::{keys, NpuSample, Snapshot};
use skia_safe::{Canvas, Paint, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 【行為】畫 NPU 整頁；frac 給曲線平滑捲動用，time 給閒置提示燈的呼吸動畫用（秒，任意起點）。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, npu: &NpuSample, frac: f32, time: f64) {
    let drv = s.static_info.details.get().and_then(|d| d.drivers.get(&npu.name));
    let y = pagekit::header(c, a, "NPU 0", &npu.name);
    let limit = s.static_info.npu_shared_limit();

    let dash = || "—".to_string();
    let spec: Vec<(String, String)> = vec![
        ("驅動程式版本".to_string(), drv.and_then(|d| d.version.clone()).unwrap_or_else(dash)),
        ("驅動程式日期".to_string(), drv.and_then(|d| d.date.clone()).unwrap_or_else(dash)),
        ("實體位置".to_string(), drv.and_then(|d| d.location.clone()).unwrap_or_else(dash)),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = 52f32.max(spec_h);
    let charts_bottom = a.bottom - bottom_h - 24.0;
    let avail = charts_bottom - y - 22.0 - 18.0 - 22.0;
    let h1 = avail * 0.72;
    let h2 = avail - h1;

    let cy = pagekit::label_row(c, a.left, a.right, y, &format!("使用率（過去 {}）", format::window(s.window_seconds)), "100%");
    let card = Rect::new(a.left, cy, a.right, cy + h1);
    let inner = pagekit::chart_card(c, card, theme::NPU, npu.usage / 100.0, 4, 10, 10.0);
    gfx::series(c, inner, s.history(keys::NPU_USAGE), 100.0, theme::NPU, frac, SeriesStyle::default());
    if npu.usage < 0.5 {
        idle_pill(c, card, time);
    }

    let my = pagekit::label_row(c, a.left, a.right, cy + h1 + 18.0, "共用記憶體使用量", &format::bytes(limit));
    let inner2 = pagekit::chart_card(c, Rect::new(a.left, my, a.right, my + h2), theme::NPU, 0.0, 2, 10, 8.0);
    gfx::series(c, inner2, s.history(keys::NPU_SHARED), limit as f32, theme::NPU, frac, SeriesStyle { glow: false, ..SeriesStyle::default() });

    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let busy = npu.usage >= 0.5;
    let items = [
        StatItem::new("使用率", format!("{:.0}%", npu.usage)).glow(Some(with_alpha(theme::NPU, 0.5))),
        StatItem::new("共用記憶體", format!("{} / {} GB", format::gb(npu.shared_used), format::gb(limit))),
        StatItem::new("狀態", if busy { "運作中" } else { "閒置" }).color(theme::NPU),
    ];
    pagekit::stat_grid(c, a.left, bottom_top + (bottom_h - 52.0) / 2.0, spec_box.left - 32.0 - a.left, 3, 66.0, &items, 24.0);
}

// 閒置提示：圓角膠囊加一顆隨 time 呼吸的光點，畫在曲線卡片正中央。
fn idle_pill(c: &Canvas, card: Rect, time: f64) {
    let text = "閒置中，等待 AI 工作負載";
    let tw = gfx::measure(text, 14.0, Face::Ui);
    let w = tw + 18.0 + 18.0 + 18.0;
    let h = 40.0;
    let r = Rect::new(card.center_x() - w / 2.0, card.center_y() - h / 2.0, card.center_x() + w / 2.0, card.center_y() + h / 2.0);
    gfx::fill_round(c, r, h / 2.0, with_alpha(theme::BACKGROUND, 0.85));
    gfx::stroke_round(c, r, h / 2.0, with_alpha(theme::NPU, 0.35), 1.0);
    // 呼吸燈：2.4 秒一個週期
    let breath = 0.35 + 0.65 * (0.5 + 0.5 * (time * std::f64::consts::PI * 2.0 / 2.4).cos()) as f32;
    let dot = Point::new(r.left + 22.0, r.center_y());
    let mut g = Paint::default();
    g.set_color(with_alpha(theme::NPU, breath));
    g.set_anti_alias(true);
    g.set_mask_filter(gfx::blur(4.0));
    c.draw_circle(dot, 6.0, &g);
    let mut p = Paint::default();
    p.set_color(with_alpha(theme::NPU, breath));
    p.set_anti_alias(true);
    c.draw_circle(dot, 4.0, &p);
    gfx::label(c, text, r.left + 36.0, r.center_y() - 10.0, 14.0, theme::TEXT_SOFT);
}
