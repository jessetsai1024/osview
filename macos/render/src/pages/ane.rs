//! Neural Engine 頁：活動量曲線（每秒中斷次數，或 M5 的讀寫記憶體時間比例；閒置時中央顯示一顆會呼吸的提示）、
//! 白話說明、統計數字與規格表。
//! 從 Windows Rust 版的 NPU 頁移植。Apple 不公開 Neural Engine 的使用率，所以這頁不畫百分比。

use osview_model::{keys, AneSample, AneSource, Snapshot};
use skia_safe::{Canvas, Paint, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 【行為】活動量曲線的刻度上限：活動時間（%）固定 100；中斷次數取整條歷史的峰值往上取 1、2、5 的整數，最少 100。
///   側欄迷你圖也用它。
pub fn scale(ane: &AneSample, history: Option<&[f32]>) -> f32 {
    if ane.source == AneSource::ActiveTime {
        return 100.0;
    }
    let peak = history.map_or(0.0, |h| h.iter().filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64)));
    format::nice_max(peak, 100.0) as f32
}

/// 【行為】畫 Neural Engine 整頁；frac 給曲線平滑捲動用，time 給閒置提示燈的呼吸動畫用（秒，任意起點）。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, ane: &AneSample, frac: f32, time: f64) {
    let y = pagekit::header(c, a, "Neural Engine", &s.static_info.cpu.name);

    let spec: Vec<(String, String)> = vec![
        ("晶片".to_string(), s.static_info.cpu.name.clone()),
        ("使用率".to_string(), "Apple 未公開".to_string()),
        ("功耗".to_string(), "macOS 27 未提供".to_string()),
        ("資料來源".to_string(), match ane.source {
            AneSource::Interrupts => "中斷次數（ane 0）",
            AneSource::ActiveTime => "讀寫記憶體的時間比例（PMP ANE0）",
        }.to_string()),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = 52f32.max(spec_h);
    let note_h = 44.0;
    let chart_bottom = a.bottom - bottom_h - 24.0 - note_h;

    let hist = s.history(keys::ANE_ACTIVITY);
    let max = scale(ane, hist);
    let what = match ane.source { AneSource::Interrupts => "每秒中斷次數", AneSource::ActiveTime => "讀寫記憶體的時間比例" };
    let top = match ane.source { AneSource::Interrupts => format!("{max:.0} 次/秒"), AneSource::ActiveTime => "100%".to_string() };
    let cy = pagekit::label_row(c, a.left, a.right, y, &format!("活動量（{what}，過去 {}）", format::window(s.window_seconds)), &top);
    let card = Rect::new(a.left, cy, a.right, chart_bottom);
    let inner = pagekit::chart_card(c, card, theme::NPU, (ane.activity / max).min(1.0), 4, 10, 10.0);
    gfx::series(c, inner, hist, max, theme::NPU, frac, SeriesStyle::default());
    if !ane.busy() {
        idle_pill(c, card, time);
    }

    // 白話說明：這個數字是什麼
    let ny = chart_bottom + 14.0;
    let (line1, line2) = match ane.source {
        AneSource::Interrupts => (
            "Apple 沒有公開 Neural Engine 的使用率。這裡畫的是它每秒向系統回報「完成一批工作」的次數：",
            "閒置時是 0，跑影像辨識、語音、Apple Intelligence 這類 AI 工作時會升到每秒數百到上千次。",
        ),
        AneSource::ActiveTime => (
            "Apple 沒有公開 Neural Engine 的使用率，這顆晶片也讀不到它的中斷次數。這裡畫的是它有在讀寫記憶體的時間比例：",
            "閒置時是 0%，跑影像辨識、語音、Apple Intelligence 這類 AI 工作時會升到接近 100%。它不等於使用率：100% 只代表一直有資料進出。",
        ),
    };
    gfx::text(c, line1, a.left, ny, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    gfx::text(c, line2, a.left, ny + 17.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);

    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let items = [
        StatItem::new("活動量", ane.text()).glow(Some(with_alpha(theme::NPU, 0.5))),
        StatItem::new("狀態", if ane.busy() { "運作中" } else { "閒置" }).color(theme::NPU),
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
