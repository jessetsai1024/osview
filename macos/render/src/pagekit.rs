//! 各頁共用的版面零件：頁首、圖表標題列、帶光暈的圖表卡片、圖例、截斷文字、統計欄位格。
//! 比 gfx 高一層：知道 mockup 的版面慣例（字級、間距），但仍不知道系統資料的意義。從 Windows Rust 版移植。

use skia_safe::{Canvas, Color, Rect};

use crate::gfx::{self, face_for, TextAlign};
use crate::theme::{self, with_alpha, Face};

/// 頁首高度（大標一行）加上和下一塊之間的間距。
pub const HEADER_HEIGHT: f32 = 60.0;

/// 【行為】在 area 頂端畫頁首：左邊 38 號粗體大標，右邊 17 號副標（靠右、過長會截斷），回傳下一塊內容的 y。
pub fn header(c: &Canvas, area: Rect, title: &str, subtitle: &str) -> f32 {
    let title_w = gfx::text(c, title, area.left, area.top, 38.0, theme::TEXT, Face::UiBold, TextAlign::Left);
    let max_sub = area.width() - title_w - 40.0;
    let sub = ellipsize(subtitle, 17.0, face_for(subtitle, false), max_sub);
    // 副標與大標底部對齊
    gfx::text(c, &sub, area.right, area.top + 20.0, 17.0, theme::TEXT_SOFT, face_for(&sub, false), TextAlign::Right);
    area.top + HEADER_HEIGHT
}

/// 【行為】畫圖表上方的標題列（左標題、右側刻度字樣，12 號淡色），回傳圖表本體應從哪個 y 開始。
pub fn label_row(c: &Canvas, left: f32, right: f32, y: f32, label: &str, right_text: &str) -> f32 {
    gfx::label(c, label, left, y, 12.0, theme::TEXT_DIM);
    if !right_text.is_empty() {
        gfx::text(c, right_text, right, y, 12.0, theme::TEXT_DIM, face_for(right_text, false), TextAlign::Right);
    }
    y + 22.0
}

/// 【行為】畫一張圖表卡片（底、邊框、外光暈與格線），回傳曲線該畫的內框矩形。
///   intensity（0～1）決定邊框亮度與光暈大小，通常傳目前負載的比例。C# 版預設格線是 4 列 10 欄、圓角 10。
pub fn chart_card(c: &Canvas, r: Rect, color: Color, intensity: f32, grid_rows: u32, grid_cols: u32, radius: f32) -> Rect {
    let k = intensity.clamp(0.0, 1.0);
    gfx::card(c, r, radius, with_alpha(color, 0.25 + k * 0.5), 10.0 + k * 26.0, with_alpha(color, 0.10 + k * 0.35));
    let inner = r.with_inset((1.0, 1.0));
    gfx::grid(c, inner, grid_rows, grid_cols);
    inner
}

/// 【行為】畫一段圖例：發光小方塊加文字（預設 12 號），回傳下一段圖例應從哪個 x 開始。
pub fn legend(c: &Canvas, x: f32, y: f32, color: Color, text: &str, size: f32) -> f32 {
    gfx::chip(c, x, y + 3.0, color, 10.0);
    let w = gfx::text(c, text, x + 16.0, y, size, theme::TEXT_SOFT, face_for(text, false), TextAlign::Left);
    x + 16.0 + w + 20.0
}

/// 【行為】文字超過 max_width 時從尾巴截斷並補「…」；放得下就原樣回傳；max_width 不大於 0 時回傳空字串。
pub fn ellipsize(s: &str, size: f32, face: Face, max_width: f32) -> String {
    if max_width <= 0.0 { return String::new(); }
    if gfx::measure(s, size, face) <= max_width { return s.to_string(); }
    let chars: Vec<char> = s.chars().collect();
    for len in (1..chars.len()).rev() {
        let t = format!("{}…", chars[..len].iter().collect::<String>().trim_end());
        if gfx::measure(&t, size, face) <= max_width { return t; }
    }
    "…".to_string()
}

/// 統計欄位：標籤、值、值的顏色（None 用預設文字色）、光暈色（None 不發光）、值下方的小註解（None 不畫）。
#[derive(Clone, Debug)]
pub struct StatItem {
    pub label: String,
    pub value: String,
    pub color: Option<Color>,
    pub glow: Option<Color>,
    pub note: Option<String>,
}

impl StatItem {
    /// 【行為】建一個沒有顏色、不發光的欄位。
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self { label: label.into(), value: value.into(), color: None, glow: None, note: None }
    }
    /// 【行為】設定值下方的小註解（11 號淡色，例如「上限 4.46 GHz」）。
    pub fn note(mut self, n: impl Into<String>) -> Self { self.note = Some(n.into()); self }
    /// 【行為】設定值的顏色。
    pub fn color(mut self, c: Color) -> Self { self.color = Some(c); self }
    /// 【行為】設定光暈色；None 不發光。
    pub fn glow(mut self, g: Option<Color>) -> Self { self.glow = g; self }
}

/// 【行為】由左到右均分放幾個統計欄位（標籤＋大數字＋可有可無的小註解），每格寬 width / columns；
///   超過 columns 時換列，列高 row_height。欄寬不夠時整組一起縮小數字字級（最小 15），讓所有數字維持同樣大小；
///   縮到最小仍放不下才截斷。註解畫在數字下方 4 DIP，呼叫端的 row_height 要留位置（約多 16）。
pub fn stat_grid(c: &Canvas, left: f32, top: f32, width: f32, columns: usize, row_height: f32, items: &[StatItem], value_size: f32) {
    let col_w = width / columns as f32;
    let room = col_w - 12.0;
    let mut size = value_size;
    for it in items {
        let w = gfx::measure(&it.value, value_size, face_for(&it.value, true));
        if w > room { size = size.min(value_size * room / w); }
    }
    let size = size.floor().max(15.0);
    for (i, it) in items.iter().enumerate() {
        let x = left + (i % columns) as f32 * col_w;
        let y = top + (i / columns) as f32 * row_height;
        let face = face_for(&it.value, true);
        let v = ellipsize(&it.value, size, face, room);
        let h = gfx::stat(c, x, y, &it.label, &v, size, it.color, face, it.glow);
        if let Some(n) = &it.note {
            let nf = face_for(n, false);
            gfx::text(c, &ellipsize(n, 11.0, nf, room), x, y + h - 2.0, 11.0, theme::TEXT_DIM, nf, TextAlign::Left);
        }
    }
}
