//! 自繪標題列：圖示、標題、「光暈」「畫面更新」「更新頻率」「曲線速度」四排選鈕、提示框。
//! 從 Windows Rust 版移植；Mac 的紅黃綠視窗按鈕由系統畫在左邊，所以這裡不畫最小化／最大化／關閉鈕，
//! 圖示與標題往右讓出 TRAFFIC_LIGHTS_WIDTH。

use osview_model::{ALLOWED_RATES, ALLOWED_SPEEDS};
use osview_render::gfx::{self, TextAlign};
use osview_render::theme::{self, with_alpha, Face};
use skia_safe::{Canvas, Color, Paint, PaintCap, PaintJoin, PaintStyle, PathBuilder, Point, Rect};

/// 標題列高度（DIP）；系統的紅黃綠按鈕會被 window::center_traffic_lights 移到這個高度的垂直中央。
pub const HEIGHT: f32 = 40.0;
/// 系統紅黃綠按鈕佔的寬度（DIP）。
const TRAFFIC_LIGHTS_WIDTH: f32 = 78.0;
const CHIP_FONT: f32 = 12.0;
const CHIP_H: f32 = 20.0;

/// 標題列上可以點的東西。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// 「更新頻率」的某一顆選鈕（每秒次數）。
    Rate(u32),
    /// 「曲線速度」的某一顆選鈕（倍數）。
    Speed(u32),
    /// 「畫面更新」的某一顆選鈕（每秒格數）。
    Fps(u32),
    /// 「光暈」的開（true）或關（false）。
    Glow(bool),
}

impl Target {
    /// 【行為】滑鼠停在上面時顯示的提示文字。
    pub fn tooltip(self) -> String {
        match self {
            Target::Rate(r) => format!("每秒取樣 {r} 次"),
            Target::Speed(v) => format!("曲線涵蓋過去 {}", osview_render::format::window(osview_model::window_seconds_for(v))),
            Target::Fps(f) => format!("畫面每秒重畫 {f} 次"),
            Target::Glow(true) => "卡片、曲線、大數字帶光暈".to_string(),
            Target::Glow(false) => "不畫光暈：OSView 自己約省 17% 耗電".to_string(),
        }
    }
}

/// 【職責】某個寬度下標題列每個可點元件的位置（DIP，原點在視窗內容左上角）。
#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// 排版時的視窗寬度（DIP）。
    pub width: f32,
    /// 每顆選鈕的位置。
    pub targets: Vec<(Rect, Target)>,
    rate_group: Rect,
    speed_group: Rect,
    fps_group: Rect,
    rate_label_x: f32,
    rate_unit_x: f32,
    speed_label_x: f32,
    speed_unit_x: f32,
    fps_label_x: f32,
    fps_unit_x: f32,
    glow_group: Rect,
    glow_label_x: f32,
}

impl Layout {
    /// 【行為】依視窗寬度（DIP）排版：右邊留 16 DIP，往左依序是「曲線速度」「更新頻率」「畫面更新」「光暈」四組選鈕。
    pub fn new(width: f32) -> Layout {
        let mut l = Layout { width, ..Default::default() };
        let x = width - 16.0;
        let (g, lx, ux) = group(&mut l.targets, x, "曲線速度", "倍", &ALLOWED_SPEEDS.map(Target::Speed));
        l.speed_group = g;
        l.speed_label_x = lx;
        l.speed_unit_x = ux;
        let (g, lx, ux) = group(&mut l.targets, lx - 18.0, "更新頻率", "次/秒", &ALLOWED_RATES.map(Target::Rate));
        l.rate_group = g;
        l.rate_label_x = lx;
        l.rate_unit_x = ux;
        let (g, lx, ux) = group(&mut l.targets, lx - 18.0, "畫面更新", "格/秒", &crate::settings::ALLOWED_FPS.map(Target::Fps));
        l.fps_group = g;
        l.fps_label_x = lx;
        l.fps_unit_x = ux;
        let (g, lx, _) = group(&mut l.targets, lx - 18.0, "光暈", "", &[Target::Glow(true), Target::Glow(false)]);
        l.glow_group = g;
        l.glow_label_x = lx;
        l
    }

    /// 【行為】點在哪顆選鈕上；不在任何選鈕上時回傳 None（標題列其他地方可以拖曳視窗）。
    pub fn hit(&self, p: Point) -> Option<Target> {
        self.targets.iter().find(|(r, _)| gfx::contains(*r, p)).map(|(_, t)| *t)
    }
}

// 由右往左排一組「標籤 [選鈕們] 單位」（單位可以是空的），right 是這組的右緣；回傳選鈕外框、標籤左緣、單位左緣
fn group(targets: &mut Vec<(Rect, Target)>, right: f32, label: &str, unit: &str, items: &[Target]) -> (Rect, f32, f32) {
    let unit_w = gfx::measure(unit, CHIP_FONT, Face::Ui);
    let unit_x = right - unit_w;
    let widths: Vec<f32> = items.iter().map(|t| chip_width(&chip_text(*t))).collect();
    let chips_w: f32 = widths.iter().sum::<f32>() + 4.0;
    let group_right = if unit.is_empty() { right } else { unit_x - 8.0 };
    let group_left = group_right - chips_w;
    let top = (HEIGHT - CHIP_H - 4.0) / 2.0;
    let mut cx = group_left + 2.0;
    for (t, w) in items.iter().zip(&widths) {
        targets.push((Rect::new(cx, top + 2.0, cx + w, top + 2.0 + CHIP_H), *t));
        cx += w;
    }
    let label_x = group_left - 8.0 - gfx::measure(label, CHIP_FONT, Face::Ui);
    (Rect::new(group_left, top, group_right, top + CHIP_H + 4.0), label_x, unit_x)
}

fn chip_text(t: Target) -> String {
    match t {
        Target::Rate(v) | Target::Speed(v) | Target::Fps(v) => v.to_string(),
        Target::Glow(on) => if on { "開" } else { "關" }.to_string(),
    }
}

fn chip_width(text: &str) -> f32 { (gfx::measure(text, CHIP_FONT, Face::Ui) + 16.0).max(26.0) }

/// 標題列要畫的狀態。
pub struct State {
    /// 目前的取樣頻率（每秒次數）。
    pub rate: u32,
    /// 目前的曲線速度（倍數）。
    pub speed: u32,
    /// 目前的畫面更新率（每秒格數）。
    pub fps: u32,
    /// 光暈是否打開。
    pub glow: bool,
    /// 滑鼠停在哪顆選鈕上。
    pub hover: Option<Target>,
}

/// 【行為】在 canvas 上方畫整條標題列（寬 layout.width、高 HEIGHT）；左邊 TRAFFIC_LIGHTS_WIDTH 留給系統的紅黃綠按鈕。
pub fn draw(c: &Canvas, layout: &Layout, st: &State) {
    let w = layout.width;
    let mut bg = Paint::default();
    bg.set_color(theme::BACKGROUND);
    c.draw_rect(Rect::new(0.0, 0.0, w, HEIGHT), &bg);
    bg.set_color(with_alpha(theme::WHITE, 0.05));
    c.draw_rect(Rect::new(0.0, HEIGHT - 1.0, w, HEIGHT), &bg);

    // 圖示：一段折線，同 Windows 版
    let mut icon = PathBuilder::new();
    let (ox, oy) = (TRAFFIC_LIGHTS_WIDTH + 12.0 - 3.0, (HEIGHT - 10.0) / 2.0 - 7.0);
    icon.move_to((3.0 + ox, 17.0 + oy));
    for (x, y) in [(8.0, 11.0), (12.0, 15.0), (17.0, 7.0), (21.0, 12.0)] { icon.line_to((x + ox, y + oy)); }
    let mut ip = Paint::default();
    ip.set_anti_alias(true);
    ip.set_style(PaintStyle::Stroke);
    ip.set_stroke_width(2.0);
    ip.set_stroke_cap(PaintCap::Round);
    ip.set_stroke_join(PaintJoin::Round);
    ip.set_color(theme::P_CORE);
    c.draw_path(&icon.detach(), &ip);
    gfx::text(c, "OSView 系統監看", TRAFFIC_LIGHTS_WIDTH + 40.0, centered(13.0), 13.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);

    for (label, unit, group, lx, ux) in [
        ("更新頻率", "次/秒", layout.rate_group, layout.rate_label_x, layout.rate_unit_x),
        ("曲線速度", "倍", layout.speed_group, layout.speed_label_x, layout.speed_unit_x),
        ("畫面更新", "格/秒", layout.fps_group, layout.fps_label_x, layout.fps_unit_x),
        ("光暈", "", layout.glow_group, layout.glow_label_x, layout.glow_group.right),
    ] {
        gfx::text(c, label, lx, centered(CHIP_FONT), CHIP_FONT, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        gfx::text(c, unit, ux, centered(CHIP_FONT), CHIP_FONT, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        gfx::fill_round(c, group, 6.0, with_alpha(theme::WHITE, 0.05));
    }

    for (r, t) in &layout.targets {
        let checked = match *t {
            Target::Rate(v) => v == st.rate,
            Target::Speed(v) => v == st.speed,
            Target::Fps(v) => v == st.fps,
            Target::Glow(on) => on == st.glow,
        };
        let (fill, fg) = if checked {
            (Some(with_alpha(theme::P_CORE, 0x33 as f32 / 255.0)), theme::P_CORE)
        } else if st.hover == Some(*t) {
            (Some(with_alpha(theme::WHITE, 0x14 as f32 / 255.0)), theme::TEXT)
        } else {
            (None, theme::TEXT_DIM)
        };
        if let Some(f) = fill { gfx::fill_round(c, *r, 4.0, f); }
        gfx::text(c, &chip_text(*t), r.center_x(), r.top + (CHIP_H - text_h(CHIP_FONT)) / 2.0, CHIP_FONT, fg, Face::Ui, TextAlign::Center);
    }
}

/// 【行為】在滑鼠附近畫提示框（圓角深色底、12 號字），會避開視窗右緣；mouse 是滑鼠位置（DIP）。
pub fn draw_tooltip(c: &Canvas, text: &str, mouse: Point, window_w: f32) {
    let w = gfx::measure(text, 12.0, Face::Ui) + 16.0;
    let h = 24.0;
    let x = (mouse.x + 4.0).min(window_w - w - 4.0).max(4.0);
    let y = mouse.y + 22.0;
    let r = Rect::new(x, y, x + w, y + h);
    gfx::fill_round(c, r, 4.0, Color::from_rgb(0x1b, 0x22, 0x2e));
    gfx::stroke_round(c, r, 4.0, with_alpha(theme::WHITE, 0.12), 1.0);
    gfx::text(c, text, x + 8.0, y + (h - text_h(12.0)) / 2.0, 12.0, theme::TEXT, Face::Ui, TextAlign::Left);
}

// 文字的行高（ascent 到 descent），用來垂直置中
fn text_h(size: f32) -> f32 {
    let (_, m) = gfx::font(Face::Ui, size).metrics();
    m.descent - m.ascent
}

fn centered(size: f32) -> f32 { (HEIGHT - text_h(size)) / 2.0 }

#[cfg(test)]
mod tests {
    use super::*;

    /// 最小視窗寬度（1240）時，最左邊那組選鈕（光暈）的標籤不能壓到左邊的「OSView 系統監看」。
    #[test]
    fn groups_fit_beside_the_title_at_min_width() {
        let l = Layout::new(1240.0);
        let title_right = TRAFFIC_LIGHTS_WIDTH + 40.0 + gfx::measure("OSView 系統監看", 13.0, Face::Ui);
        eprintln!("標題右緣 {title_right:.0}，光暈標籤左緣 {:.0}", l.glow_label_x);
        assert!(l.glow_label_x > title_right + 16.0);
        assert_eq!(l.targets.iter().filter(|(_, t)| matches!(t, Target::Glow(_))).count(), 2);
    }
}
