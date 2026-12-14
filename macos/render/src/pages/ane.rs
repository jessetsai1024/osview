//! Neural Engine 與媒體引擎頁：ANE 活動量曲線（每秒中斷次數，或 M5 的讀寫記憶體時間比例；閒置時中央顯示一顆會呼吸的提示）、
//! 媒體引擎（硬體影片編碼、解碼、縮放）的活動時間曲線、白話說明、統計數字與規格表。
//! 從 Windows Rust 版的 NPU 頁移植。Apple 不公開 Neural Engine 的使用率，所以這頁不畫百分比。

use osview_model::{keys, AneSample, AneSource, MediaSample, Snapshot};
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
    let title = if s.media.is_some() { "Neural Engine 與媒體引擎" } else { "Neural Engine" };
    let y = pagekit::header(c, a, title, &s.static_info.cpu.name);

    let spec: Vec<(String, String)> = vec![
        ("晶片".to_string(), s.static_info.cpu.name.clone()),
        ("使用率".to_string(), "Apple 未公開".to_string()),
        ("功耗".to_string(), "macOS 27 未提供".to_string()),
        ("資料來源".to_string(), match ane.source {
            AneSource::Interrupts => "中斷次數（ane 0）",
            AneSource::ActiveTime => "讀寫記憶體的時間比例（PMP ANE0）",
        }.to_string()),
    ];
    let mut spec = spec;
    if let (AneSource::ActiveTime, Some(i)) = (ane.source, ane.interrupts_per_sec) {
        spec.push(("中斷次數".to_string(), format!("{i:.0} 次/秒")));
    }
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = 52f32.max(spec_h);
    let note_h = 44.0;
    // 有媒體引擎時，下面再放一張圖（標題 22 + 圖 + 一行說明 26）
    let media_h = if s.media.is_some() { ((a.bottom - bottom_h - 24.0 - note_h - y) * 0.42).max(120.0) } else { 0.0 };
    let chart_bottom = a.bottom - bottom_h - 24.0 - note_h - media_h;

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
            "Apple 沒有公開 Neural Engine 的使用率。這裡畫的是它在大量讀寫記憶體的時間比例（只開著待命的時間不算）：",
            "閒置時是 0%，跑影像辨識、語音、Apple Intelligence 這類 AI 工作時會升高，在 M4 上實測跟它的耗電成正比。它不等於使用率。",
        ),
    };
    gfx::text(c, line1, a.left, ny, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    gfx::text(c, line2, a.left, ny + 17.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);

    if let Some(m) = &s.media {
        draw_media(c, Rect::new(a.left, chart_bottom + note_h + 10.0, a.right, chart_bottom + note_h + media_h), s, m, frac);
    }

    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let mut items = vec![
        StatItem::new("ANE 活動量", ane.text()).glow(Some(with_alpha(theme::NPU, 0.5))),
        StatItem::new("ANE 狀態", if ane.busy() { "運作中" } else { "閒置" }).color(theme::NPU),
    ];
    if let Some(m) = &s.media {
        items.push(StatItem::new("影片編碼", format!("{:.0}%", m.encode)).color(MEDIA_ENCODE));
        items.push(StatItem::new("影片解碼", format!("{:.0}%", m.decode)).color(MEDIA_DECODE));
    }
    let cols = items.len().max(3);
    pagekit::stat_grid(c, a.left, bottom_top + (bottom_h - 52.0) / 2.0, spec_box.left - 32.0 - a.left, cols, 66.0, &items, 24.0);
}

/// 媒體引擎各單元的顏色。
const MEDIA_ENCODE: skia_safe::Color = theme::NETWORK;
const MEDIA_DECODE: skia_safe::Color = theme::P_CORE;
const MEDIA_SCALER: skia_safe::Color = theme::E_CORE;

/// 【行為】媒體引擎的一行摘要（側欄用）：有在動的單元，例如「解碼 47%・縮放 48%」；都沒在動時「媒體引擎閒置」。
pub fn media_summary(m: &MediaSample) -> String {
    let parts: Vec<String> = [("編碼", m.encode), ("解碼", m.decode), ("縮放", m.scaler)]
        .iter()
        .filter(|(_, v)| *v >= 1.0)
        .map(|(n, v)| format!("{n} {v:.0}%"))
        .collect();
    if parts.is_empty() { "媒體引擎閒置".to_string() } else { parts.join("・") }
}

/// 在 r 裡畫媒體引擎：標題列（圖例）、三條 0～100% 曲線、一行說明。
fn draw_media(c: &Canvas, r: Rect, s: &Snapshot, m: &MediaSample, frac: f32) {
    let mut lx = r.left + gfx::label(c, "媒體引擎（讀寫記憶體的時間比例）", r.left, r.top, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, r.top, MEDIA_ENCODE, &format!("編碼 {:.0}%", m.encode), 12.0);
    lx = pagekit::legend(c, lx, r.top, MEDIA_DECODE, &format!("解碼 {:.0}%", m.decode), 12.0);
    pagekit::legend(c, lx, r.top, MEDIA_SCALER, &format!("縮放 {:.0}%", m.scaler), 12.0);
    gfx::text(c, "100%", r.right, r.top, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let busy = m.encode.max(m.decode).max(m.scaler);
    let card = Rect::new(r.left, r.top + 22.0, r.right, r.bottom - 26.0);
    let inner = pagekit::chart_card(c, card, MEDIA_DECODE, busy / 100.0 * 0.6, 4, 10, 10.0);
    let line = SeriesStyle { fill: false, ..SeriesStyle::default() };
    gfx::series(c, inner, s.history(keys::MEDIA_ENCODE), 100.0, MEDIA_ENCODE, frac, line);
    gfx::series(c, inner, s.history(keys::MEDIA_DECODE), 100.0, MEDIA_DECODE, frac, line);
    gfx::series(c, inner, s.history(keys::MEDIA_SCALER), 100.0, MEDIA_SCALER, frac, line);
    gfx::text(c, "編碼：錄影、轉檔、視訊會議、螢幕分享；解碼：播放影片；縮放：畫面縮放與格式轉換。不等於使用率。",
        r.left, r.bottom - 18.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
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
    if gfx::glow_enabled() {
        let mut g = Paint::default();
        g.set_color(with_alpha(theme::NPU, breath));
        g.set_anti_alias(true);
        g.set_mask_filter(gfx::blur(4.0));
        c.draw_circle(dot, 6.0, &g);
    }
    let mut p = Paint::default();
    p.set_color(with_alpha(theme::NPU, breath));
    p.set_anti_alias(true);
    c.draw_circle(dot, 4.0, &p);
    gfx::label(c, text, r.left + 36.0, r.center_y() - 10.0, 14.0, theme::TEXT_SOFT);
}
