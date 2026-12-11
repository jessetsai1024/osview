//! 自繪標題列：圖示、標題、溫度提示、「畫面更新」「更新頻率」「曲線速度」三排選鈕、最小化／最大化／關閉鈕、提示框。
//! 對應 C# 版 MainWindow.xaml 的標題列（WPF WindowChrome）；外觀照抄它的尺寸與配色。

use osview_core::{ALLOWED_RATES, ALLOWED_SPEEDS};
use osview_render::gfx::{self, TextAlign};
use osview_render::theme::{self, with_alpha, Face};
use skia_safe::{Canvas, Color, Paint, PaintCap, PaintJoin, PaintStyle, PathBuilder, Point, Rect};

/// 標題列高度（DIP）。
pub const HEIGHT: f32 = 40.0;
const BUTTON_W: f32 = 46.0;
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
    /// 最小化鈕。
    Minimize,
    /// 最大化／還原鈕。
    Maximize,
    /// 關閉鈕。
    Close,
}

impl Target {
    /// 【行為】滑鼠停在上面時顯示的提示文字。
    pub fn tooltip(self, maximized: bool) -> String {
        match self {
            Target::Rate(r) => format!("每秒取樣 {r} 次"),
            Target::Speed(v) => format!("曲線涵蓋過去 {}", osview_render::format::window(osview_core::window_seconds_for(v))),
            Target::Fps(f) => format!("畫面每秒重畫 {f} 次"),
            Target::Minimize => "最小化".into(),
            Target::Maximize => if maximized { "還原".into() } else { "最大化".into() },
            Target::Close => "關閉".into(),
        }
    }
}

/// 【職責】某個寬度下標題列每個可點元件的位置（DIP，原點在視窗內容左上角）。
/// 【執行緒】純資料，視窗執行緒（判斷可拖曳區）與繪圖執行緒（畫、處理點擊）各自依寬度算一份，結果相同。
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub width: f32,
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
}

impl Layout {
    /// 【行為】依視窗寬度（DIP）排版；右邊依序是關閉、最大化、最小化鈕，再往左依序是「曲線速度」「更新頻率」「畫面更新」三組選鈕。
    pub fn new(width: f32) -> Layout {
        let mut l = Layout { width, ..Default::default() };
        let mut x = width;
        for t in [Target::Close, Target::Maximize, Target::Minimize] {
            l.targets.push((Rect::new(x - BUTTON_W, 0.0, x, HEIGHT), t));
            x -= BUTTON_W;
        }
        x -= 18.0;
        let (g, lx, ux) = group(&mut l.targets, x, "曲線速度", "倍", &ALLOWED_SPEEDS.map(Target::Speed));
        l.speed_group = g;
        l.speed_label_x = lx;
        l.speed_unit_x = ux;
        x = lx - 18.0;
        let (g, lx, ux) = group(&mut l.targets, x, "更新頻率", "次/秒", &ALLOWED_RATES.map(Target::Rate));
        l.rate_group = g;
        l.rate_label_x = lx;
        l.rate_unit_x = ux;
        x = lx - 18.0;
        let (g, lx, ux) = group(&mut l.targets, x, "畫面更新", "格/秒", &crate::settings::ALLOWED_FPS.map(Target::Fps));
        l.fps_group = g;
        l.fps_label_x = lx;
        l.fps_unit_x = ux;
        l
    }

    /// 【行為】點在哪個可點元件上；不在任何元件上時回傳 None（標題列其他地方可以拖曳視窗）。
    pub fn hit(&self, p: Point) -> Option<Target> {
        self.targets.iter().find(|(r, _)| gfx::contains(*r, p)).map(|(_, t)| *t)
    }
}

// 由右往左排一組「標籤 [選鈕們] 單位」，right 是這組的右緣；回傳選鈕外框、標籤左緣、單位左緣
fn group(targets: &mut Vec<(Rect, Target)>, right: f32, label: &str, unit: &str, items: &[Target]) -> (Rect, f32, f32) {
    let unit_w = gfx::measure(unit, CHIP_FONT, Face::Ui);
    let unit_x = right - unit_w;
    let widths: Vec<f32> = items.iter().map(|t| chip_width(&chip_text(*t))).collect();
    let chips_w: f32 = widths.iter().sum::<f32>() + 4.0;
    let group_right = unit_x - 8.0;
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
    match t { Target::Rate(v) | Target::Speed(v) | Target::Fps(v) => v.to_string(), _ => String::new() }
}

fn chip_width(text: &str) -> f32 { (gfx::measure(text, CHIP_FONT, Face::Ui) + 16.0).max(26.0) }

/// 標題列要畫的狀態。
pub struct State<'a> {
    pub rate: u32,
    pub speed: u32,
    /// 目前的畫面更新率（每秒格數）。
    pub fps: u32,
    pub hover: Option<Target>,
    pub maximized: bool,
    /// 溫度提示（橘字）；None 不顯示。
    pub temp_hint: Option<&'a str>,
}

/// 【行為】在 canvas 上方畫整條標題列（寬 layout.width、高 HEIGHT）。
pub fn draw(c: &Canvas, layout: &Layout, st: &State) {
    let w = layout.width;
    let mut bg = Paint::default();
    bg.set_color(theme::BACKGROUND);
    c.draw_rect(Rect::new(0.0, 0.0, w, HEIGHT), &bg);
    bg.set_color(with_alpha(theme::WHITE, 0.05));
    c.draw_rect(Rect::new(0.0, HEIGHT - 1.0, w, HEIGHT), &bg);

    // 圖示：一段折線，仿 C# 版的 Path「M3,17 L8,11 L12,15 L17,7 L21,12」
    let mut icon = PathBuilder::new();
    let (ox, oy) = (16.0 - 3.0, (HEIGHT - 10.0) / 2.0 - 7.0);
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

    let title_w = gfx::text(c, "OSView 系統監看", 44.0, centered(13.0), 13.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);
    if let Some(hint) = st.temp_hint {
        gfx::text(c, hint, 44.0 + title_w + 18.0, centered(12.0), 12.0, theme::WARN, Face::Ui, TextAlign::Left);
    }

    for (label, unit, group, lx, ux) in [
        ("更新頻率", "次/秒", layout.rate_group, layout.rate_label_x, layout.rate_unit_x),
        ("曲線速度", "倍", layout.speed_group, layout.speed_label_x, layout.speed_unit_x),
        ("畫面更新", "格/秒", layout.fps_group, layout.fps_label_x, layout.fps_unit_x),
    ] {
        gfx::text(c, label, lx, centered(CHIP_FONT), CHIP_FONT, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        gfx::text(c, unit, ux, centered(CHIP_FONT), CHIP_FONT, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        gfx::fill_round(c, group, 6.0, with_alpha(theme::WHITE, 0.05));
    }

    for (r, t) in &layout.targets {
        let hovered = st.hover == Some(*t);
        match t {
            Target::Rate(v) | Target::Speed(v) | Target::Fps(v) => {
                let checked = match t {
                    Target::Rate(_) => *v == st.rate,
                    Target::Speed(_) => *v == st.speed,
                    _ => *v == st.fps,
                };
                let (fill, fg) = if checked {
                    (Some(with_alpha(theme::P_CORE, 0x33 as f32 / 255.0)), theme::P_CORE)
                } else if hovered {
                    (Some(with_alpha(theme::WHITE, 0x14 as f32 / 255.0)), theme::TEXT)
                } else {
                    (None, theme::TEXT_DIM)
                };
                if let Some(f) = fill { gfx::fill_round(c, *r, 4.0, f); }
                gfx::text(c, &v.to_string(), r.center_x(), r.top + (CHIP_H - text_h(CHIP_FONT)) / 2.0, CHIP_FONT, fg, Face::Ui, TextAlign::Center);
            }
            _ => {
                let close = *t == Target::Close;
                if hovered {
                    let fill = if close { Color::from_rgb(0xC4, 0x2B, 0x1C) } else { with_alpha(theme::WHITE, 0x14 as f32 / 255.0) };
                    let mut p = Paint::default();
                    p.set_color(fill);
                    c.draw_rect(*r, &p);
                }
                draw_glyph(c, *r, *t, st.maximized, if hovered { Color::WHITE } else { theme::TEXT_DIM });
            }
        }
    }
}

/// 【行為】在滑鼠附近畫提示框（圓角深色底、12 號字），會避開視窗右緣與下緣；mouse 是滑鼠位置（DIP）。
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

fn draw_glyph(c: &Canvas, r: Rect, t: Target, maximized: bool, color: Color) {
    let mut p = Paint::default();
    p.set_anti_alias(true);
    p.set_style(PaintStyle::Stroke);
    p.set_stroke_width(1.0);
    p.set_color(color);
    let (ox, oy) = ((r.center_x() - 5.0).round(), (r.center_y() - 5.0).round());
    let mut b = PathBuilder::new();
    match t {
        Target::Minimize => { b.move_to((ox, oy + 5.5)); b.line_to((ox + 10.0, oy + 5.5)); }
        Target::Close => { b.move_to((ox, oy)); b.line_to((ox + 10.0, oy + 10.0)); b.move_to((ox + 10.0, oy)); b.line_to((ox, oy + 10.0)); }
        Target::Maximize if maximized => {
            // 還原圖示：兩個疊在一起的方框
            b.move_to((ox + 2.5, oy + 0.5)); b.line_to((ox + 9.5, oy + 0.5)); b.line_to((ox + 9.5, oy + 7.5));
            b.move_to((ox + 0.5, oy + 2.5)); b.line_to((ox + 7.5, oy + 2.5)); b.line_to((ox + 7.5, oy + 9.5)); b.line_to((ox + 0.5, oy + 9.5)); b.close();
        }
        Target::Maximize => { b.move_to((ox + 0.5, oy + 0.5)); b.line_to((ox + 9.5, oy + 0.5)); b.line_to((ox + 9.5, oy + 9.5)); b.line_to((ox + 0.5, oy + 9.5)); b.close(); }
        _ => {}
    }
    c.draw_path(&b.detach(), &p);
}

// 文字的行高（ascent 到 descent），用來垂直置中
fn text_h(size: f32) -> f32 {
    let (_, m) = gfx::font(Face::Ui, size).metrics();
    m.descent - m.ascent
}

fn centered(size: f32) -> f32 { (HEIGHT - text_h(size)) / 2.0 }
