//! 各頁共用的繪圖基本動作：文字、卡片、格線、會平滑捲動的曲線、環狀儀表。只管「怎麼畫」，不知道系統資料的意義。
//! 座標一律是 DIP；DPI 縮放由呼叫端在 canvas 上先 scale 好。對應 C# 版 Gfx.cs。
//! 【執行緒】字型與模糊快取是 thread_local，每條繪圖執行緒各一份。

use std::cell::RefCell;
use std::collections::HashMap;

use skia_safe::gradient::{shaders, Colors, Gradient, Interpolation};
use skia_safe::utils::text_utils::Align;
use skia_safe::{
    font, BlurStyle, Canvas, ClipOp, Color, Color4f, Font, MaskFilter, Paint, PaintCap, PaintJoin, PaintStyle, Path, PathBuilder,
    PathEffect, Point, RRect, Rect, TileMode,
};

use crate::theme::{self, with_alpha, Face};

/// 文字對齊方式；Right 時 x 是右緣，Center 時是中心。
pub use skia_safe::utils::text_utils::Align as TextAlign;

thread_local! {
    static FONTS: RefCell<HashMap<(Face, u32), Font>> = RefCell::new(HashMap::new());
    static BLURS: RefCell<HashMap<i32, MaskFilter>> = RefCell::new(HashMap::new());
}

const GLOW_LAYERS: [(f32, f32); 3] = [(6.0, 0.06), (3.5, 0.12), (1.6, 0.28)];

/// 光暈總開關，預設開；見 set_glow。
static GLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// 【行為】打開或關掉所有光暈：卡片外光暈、曲線的發光層、儀表弧與大數字的模糊光暈、圖例小方塊與記憶體條的光暈。
///   關掉時這些效果直接不畫，形狀、顏色、文字都不變。任何執行緒都能呼叫，下一格畫面生效。
pub fn set_glow(on: bool) {
    GLOW.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// 光暈目前是否打開（set_glow 設的值，預設 true）。頁面自己畫光暈時要先看這個。
pub fn glow_enabled() -> bool {
    GLOW.load(std::sync::atomic::Ordering::Relaxed)
}

/// 【行為】取得（並快取）指定字型與大小的 Font；同樣的參數共用同一份設定（次像素定位、次像素反鋸齒）。
pub fn font(face: Face, size: f32) -> Font {
    FONTS.with(|f| {
        f.borrow_mut()
            .entry((face, size.to_bits()))
            .or_insert_with(|| {
                let mut ft = Font::new(face.typeface(), size);
                ft.set_edging(font::Edging::SubpixelAntiAlias);
                ft.set_subpixel(true);
                ft
            })
            .clone()
    })
}

/// 【行為】取得（並快取）指定強度的高斯模糊遮罩；sigma 以 0.5 為單位取整後共用。
/// 【設計備註】不要拿它畫每一影格都在移動的形狀（例如捲動中的曲線）：GPU 後端會替每個新形狀建模糊快取，記憶體會一路漲。
pub fn blur(sigma: f32) -> MaskFilter {
    let key = (sigma * 2.0).round() as i32;
    BLURS.with(|b| {
        b.borrow_mut()
            .entry(key)
            .or_insert_with(|| MaskFilter::blur(BlurStyle::Normal, key as f32 / 2.0, None).expect("模糊遮罩建立失敗"))
            .clone()
    })
}

fn paint(color: Color) -> Paint {
    let mut p = Paint::default();
    p.set_color(color);
    p.set_anti_alias(true);
    p
}

fn stroke(color: Color, width: f32) -> Paint {
    let mut p = paint(color);
    p.set_style(PaintStyle::Stroke);
    p.set_stroke_width(width);
    p
}

/// 【行為】以「字的頂端」為 y 畫一行文字，回傳寬度。align 為 Right 時 x 是右緣，Center 時是中心。
pub fn text(c: &Canvas, s: &str, x: f32, y_top: f32, size: f32, color: Color, face: Face, align: Align) -> f32 {
    let f = font(face, size);
    let baseline = y_top - f.metrics().1.ascent;
    c.draw_str_align(s, (x, baseline), &f, &paint(color), align);
    f.measure_str(s, None).0
}

/// 【行為】同 text，靠左對齊、介面字型；最常用的寫法。
pub fn label(c: &Canvas, s: &str, x: f32, y_top: f32, size: f32, color: Color) -> f32 {
    text(c, s, x, y_top, size, color, Face::Ui, Align::Left)
}

/// 【行為】同 text，但多畫一層同色的模糊光暈（大數字用）；光暈關掉（set_glow）時跟 text 一樣。
pub fn glow_text(c: &Canvas, s: &str, x: f32, y_top: f32, size: f32, color: Color, glow: Color, face: Face, align: Align) -> f32 {
    let f = font(face, size);
    let baseline = y_top - f.metrics().1.ascent;
    if glow_enabled() {
        let mut g = paint(glow);
        g.set_mask_filter(blur(size * 0.18));
        c.draw_str_align(s, (x, baseline), &f, &g, align);
    }
    text(c, s, x, y_top, size, color, face, align)
}

/// 【行為】量文字寬度（DIP），不畫。
pub fn measure(s: &str, size: f32, face: Face) -> f32 {
    font(face, size).measure_str(s, None).0
}

/// 【行為】填一個圓角矩形。
pub fn fill_round(c: &Canvas, r: Rect, radius: f32, color: Color) {
    c.draw_round_rect(r, radius, radius, &paint(color));
}

/// 【行為】描一個圓角矩形的邊（線在矩形內側半像素對齊）。
pub fn stroke_round(c: &Canvas, r: Rect, radius: f32, color: Color, width: f32) {
    let inset = r.with_inset((width / 2.0, width / 2.0));
    c.draw_round_rect(inset, radius, radius, &stroke(color, width));
}

/// 【行為】畫圖表卡片：外光暈（glow_blur 為 0、glow_color 透明或光暈關掉時不畫）、不透明底、邊框。
///   光暈與邊框的強度由呼叫端依負載決定。
pub fn card(c: &Canvas, r: Rect, radius: f32, border: Color, glow_blur: f32, glow_color: Color) {
    if glow_blur > 0.5 && glow_color.a() > 0 && glow_enabled() {
        // 用 Normal 模糊畫在卡片後面、再用不透明的卡片底蓋掉內側；模糊強度取 2 的倍數，GPU 的模糊快取才能重複使用
        let sigma = ((glow_blur / 4.0).round() * 2.0).max(1.0);
        let mut g = paint(glow_color);
        g.set_mask_filter(blur(sigma));
        c.draw_round_rect(r, radius, radius, &g);
    }
    fill_round(c, r, radius, theme::CARD_FILL);
    stroke_round(c, r, radius, border, 1.0);
}

/// 【行為】在矩形內畫淡格線：橫向 rows 等分、縱向 cols 等分（只畫內部線，不畫外框）。
pub fn grid(c: &Canvas, r: Rect, rows: u32, cols: u32) {
    let h = stroke(with_alpha(theme::WHITE, 0.045), 1.0);
    let v = stroke(with_alpha(theme::WHITE, 0.035), 1.0);
    for i in 1..rows {
        let y = (r.top + r.height() * i as f32 / rows as f32).round() + 0.5;
        c.draw_line((r.left, y), (r.right, y), &h);
    }
    for i in 1..cols {
        let x = (r.left + r.width() * i as f32 / cols as f32).round() + 0.5;
        c.draw_line((x, r.top), (x, r.bottom), &v);
    }
}

/// 曲線的畫法選項；預設是有填色、有光暈、實線、線寬 1.6。
#[derive(Clone, Copy, Debug)]
pub struct SeriesStyle {
    pub fill: bool,
    pub glow: bool,
    pub dashed: bool,
    pub width: f32,
}

impl Default for SeriesStyle {
    fn default() -> Self { Self { fill: true, glow: true, dashed: false, width: 1.6 } }
}

/// 【行為】在矩形內畫一條時間序列（最右邊是現在、往左是較舊的取樣），可選擇漸層填色、光暈（光暈總開關關掉時不畫）、虛線。
///   values 由舊到新排列，最後一格是最新一筆；長度減 2 視為矩形寬度內的取樣間隔數，所以點距固定。
///   NaN 的格子會讓曲線斷開。數值依 max 正規化，超過的截在頂端。
///   frac（-1～1）是曲線往左平移幾個點距，達成平滑捲動：0 時最新一點在右緣，-1 時最新一點在右緣外一格、
///   最舊兩點剛好到左緣。超出矩形的部分會被裁掉。點距小於 3 DIP 時改用直線連接（點已經夠密）。
///   values 為 None、少於 3 筆或 max 不大於 0 時什麼都不畫。
pub fn series(c: &Canvas, r: Rect, values: Option<&[f32]>, max: f32, color: Color, frac: f32, style: SeriesStyle) {
    let Some(values) = values else { return };
    if values.len() < 3 || max <= 0.0 { return; }
    let n = values.len();
    let step = r.width() / (n - 2) as f32;
    let smooth = step >= 3.0;
    let mut segments: Vec<Vec<Point>> = Vec::new();
    let mut open = false;
    for (i, &v) in values.iter().enumerate() {
        if v.is_nan() { open = false; continue; }
        let x = r.right - ((n - 1 - i) as f32 + frac) * step;
        let y = r.bottom - (v / max).clamp(0.0, 1.0) * (r.height() - 2.0) - 1.0;
        if !open { segments.push(Vec::new()); open = true; }
        segments.last_mut().unwrap().push(Point::new(x, y));
    }

    c.save();
    c.clip_rect(r, ClipOp::Intersect, false);
    let dash = if style.dashed { PathEffect::dash(&[4.0, 3.0], 0.0) } else { None };
    for pts in segments.iter().filter(|p| p.len() >= 2) {
        let line = smooth_path(pts, None, smooth);
        if style.fill {
            let area = smooth_path(pts, Some(r.bottom), smooth);
            let colors = [Color4f::from(with_alpha(color, 0.42)), Color4f::from(with_alpha(color, 0.0))];
            let grad = Gradient::new(Colors::new(&colors, None, TileMode::Clamp, None), Interpolation::default());
            if let Some(shader) = shaders::linear_gradient(((0.0, r.top), (0.0, r.bottom)), &grad, None) {
                let mut fp = Paint::default();
                fp.set_anti_alias(true);
                fp.set_shader(shader);
                c.draw_path(&area, &fp);
            }
        }
        if style.glow && glow_enabled() {
            // 光暈用三層由寬到窄的半透明描邊疊出來，不用模糊遮罩：曲線每影格都在平移，
            // 模糊遮罩會讓 GPU 後端為每一個新形狀建快取，記憶體一路漲
            let mut gp = stroke(color, style.width);
            gp.set_stroke_join(PaintJoin::Round);
            gp.set_stroke_cap(PaintCap::Round);
            gp.set_path_effect(dash.clone());
            for (extra, alpha) in GLOW_LAYERS {
                gp.set_stroke_width(style.width + extra);
                gp.set_color(with_alpha(color, alpha));
                c.draw_path(&line, &gp);
            }
        }
        let mut lp = stroke(color, style.width);
        lp.set_stroke_join(PaintJoin::Round);
        lp.set_path_effect(dash.clone());
        c.draw_path(&line, &lp);
    }
    c.restore();
}

/// 【行為】畫環狀或弧形儀表：先畫整段淡色軌道，再從 start_deg 起畫 fraction（0～1）比例的亮色弧。
///   sweep_deg 是整條軌道的角度（360 是完整圓環，270 是溫度計式的弧）；glow 為 true 且光暈開著時亮色弧帶模糊光暈。
pub fn ring(c: &Canvas, center: Point, radius: f32, stroke_w: f32, fraction: f32, color: Color, start_deg: f32, sweep_deg: f32, glow: bool) {
    let oval = Rect::new(center.x - radius, center.y - radius, center.x + radius, center.y + radius);
    let mut track = stroke(with_alpha(theme::WHITE, 0.07), stroke_w);
    track.set_stroke_cap(if sweep_deg < 360.0 { PaintCap::Round } else { PaintCap::Butt });
    c.draw_path(&arc(oval, start_deg, sweep_deg), &track);
    let sweep = sweep_deg * fraction.clamp(0.0, 1.0);
    if sweep < 0.5 { return; }
    let a = arc(oval, start_deg, sweep);
    if glow && glow_enabled() {
        let mut g = stroke(with_alpha(color, 0.8), stroke_w);
        g.set_stroke_cap(PaintCap::Round);
        g.set_mask_filter(blur(5.0));
        c.draw_path(&a, &g);
    }
    let mut p = stroke(color, stroke_w);
    p.set_stroke_cap(PaintCap::Round);
    c.draw_path(&a, &p);
}

/// 【行為】畫圖例用的發光小方塊（size × size），左上角在 (x, y)；光暈關掉時只畫方塊。
pub fn chip(c: &Canvas, x: f32, y: f32, color: Color, size: f32) {
    let r = Rect::new(x, y, x + size, y + size);
    if glow_enabled() {
        let mut g = paint(with_alpha(color, 0.9));
        g.set_mask_filter(blur(3.0));
        c.draw_round_rect(r, 3.0, 3.0, &g);
    }
    fill_round(c, r, 3.0, color);
}

/// 【行為】畫一個「標籤 + 大數字」的統計欄位：上面是 12 號淡色標籤，下面是大數字；回傳佔用的高度。
///   value_color 為 None 時用主要文字色；glow 有值時數字帶光暈；value_face 通常用 face_for(value, true)。
pub fn stat(c: &Canvas, x: f32, y: f32, label_text: &str, value: &str, value_size: f32, value_color: Option<Color>, value_face: Face, glow: Option<Color>) -> f32 {
    label(c, label_text, x, y, 12.0, theme::TEXT_DIM);
    let color = value_color.unwrap_or(theme::TEXT);
    match glow {
        Some(g) => glow_text(c, value, x, y + 20.0, value_size, color, g, value_face, Align::Left),
        None => text(c, value, x, y + 20.0, value_size, color, value_face, Align::Left),
    };
    20.0 + value_size * 1.25
}

/// 【行為】畫右下角那種規格表：半透明圓角框，左欄標籤、右欄值，回傳框的矩形。
///   right 是框的右緣，框依內容自動決定寬度；top 是框的上緣。
pub fn spec_table(c: &Canvas, right: f32, top: f32, rows: &[(String, String)]) -> Rect {
    const SIZE: f32 = 13.0;
    const ROW_H: f32 = 21.0;
    const PAD_X: f32 = 18.0;
    const PAD_Y: f32 = 14.0;
    const GAP: f32 = 18.0;
    let key_w = rows.iter().map(|(k, _)| measure(k, SIZE, Face::Ui)).fold(0.0, f32::max);
    let val_w = rows.iter().map(|(_, v)| measure(v, SIZE, face_for(v, false))).fold(0.0, f32::max);
    let w = PAD_X * 2.0 + key_w + GAP + val_w;
    let h = PAD_Y * 2.0 + rows.len() as f32 * ROW_H - 4.0;
    let bx = Rect::new(right - w, top, right, top + h);
    fill_round(c, bx, 12.0, with_alpha(theme::WHITE, 0.03));
    stroke_round(c, bx, 12.0, with_alpha(theme::WHITE, 0.06), 1.0);
    let mut y = top + PAD_Y;
    for (k, v) in rows {
        label(c, k, bx.left + PAD_X, y, SIZE, theme::TEXT_DIM);
        text(c, v, bx.left + PAD_X + key_w + GAP, y, SIZE, theme::TEXT, face_for(v, false), Align::Left);
        y += ROW_H;
    }
    bx
}

/// 【行為】字串只含 ASCII（加上 °、—、×）時回傳等寬字型，否則回傳可顯示中文的介面字型；bold 選粗體版。
pub fn face_for(s: &str, bold: bool) -> Face {
    let cjk = s.chars().any(|ch| ch as u32 > 0x7E && !matches!(ch, '°' | '—' | '×'));
    match (cjk, bold) {
        (true, false) => Face::Ui,
        (true, true) => Face::UiBold,
        (false, false) => Face::Mono,
        (false, true) => Face::MonoBold,
    }
}

/// 【行為】點是否落在矩形內（含左、上緣，不含右、下緣）。
pub fn contains(r: Rect, p: Point) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

/// 【行為】把圓角矩形裁成可見區（側欄選取色條用）。
pub fn clip_round(c: &Canvas, r: Rect, radius: f32) {
    c.clip_rrect(RRect::new_rect_xy(r, radius, radius), ClipOp::Intersect, true);
}

fn arc(oval: Rect, start_deg: f32, sweep_deg: f32) -> Path {
    let mut b = PathBuilder::new();
    b.add_arc(oval, start_deg, sweep_deg);
    b.detach()
}

// Catmull-Rom 轉三次貝茲，讓折線變成平滑曲線；close_to_y 有值時往下封口成填色區域；smooth 為 false 時直接連直線
fn smooth_path(p: &[Point], close_to_y: Option<f32>, smooth: bool) -> Path {
    let mut path = PathBuilder::new();
    path.move_to(p[0]);
    for i in 0..p.len() - 1 {
        if !smooth {
            path.line_to(p[i + 1]);
            continue;
        }
        let a = p[i.saturating_sub(1)];
        let b = p[i];
        let d = p[i + 1];
        let e = p[(i + 2).min(p.len() - 1)];
        // 控制點的 y 夾在這一段兩端之間，曲線就不會在尖峰後衝過底線或頂線
        let (lo, hi) = (b.y.min(d.y), b.y.max(d.y));
        path.cubic_to(
            (b.x + (d.x - a.x) / 6.0, (b.y + (d.y - a.y) / 6.0).clamp(lo, hi)),
            (d.x - (e.x - b.x) / 6.0, (d.y - (e.y - b.y) / 6.0).clamp(lo, hi)),
            d,
        );
    }
    if let Some(bottom) = close_to_y {
        path.line_to((p[p.len() - 1].x, bottom));
        path.line_to((p[0].x, bottom));
        path.close();
    }
    path.detach()
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 從 C# 版 Gfx.cs 移植。曲線光暈不可用模糊遮罩（C# 版 GL 後端實測私有記憶體每秒漲 20～40 MB），
//   用三層半透明描邊；卡片模糊 sigma 取 2 的倍數。D3D 後端是否同樣會漲未驗證，移植完要浸泡測試。
// 2026-12-10 Catmull-Rom 在尖峰後會衝出底線；控制點 y 夾在每段兩端之間（單調）就不會。
// #endregion
