//! 畫 OSView 的 Windows 應用程式圖示（.ico）：與 Mac 版 make_icon 同一張圖（深色圓角方塊、發光的效能核心青色曲線
//! 加一條節能核心橘色曲線），但方塊撐滿畫布、不畫陰影，符合 Windows 圖示的留白慣例。
//! 每個尺寸各自重畫（不是縮小大圖），打包成 PNG 格式的 ICO。
//! 用法：cargo run -p osview-render --example make_icon -- 輸出.ico

use skia_safe::gradient::{shaders, Colors, Gradient, Interpolation};
use skia_safe::{
    surfaces, BlurStyle, Color, Color4f, EncodedImageFormat, MaskFilter, Paint, PaintCap, PaintJoin, PaintStyle, PathBuilder, Point, RRect,
    Rect, TileMode,
};

use osview_render::theme;

// ICO 裡要放的尺寸；Windows 依顯示位置與 DPI 挑最接近的一張
const SIZES: [u32; 7] = [256, 128, 64, 48, 32, 24, 16];

fn gradient(p0: (f32, f32), p1: (f32, f32), c0: Color, c1: Color) -> Option<skia_safe::Shader> {
    let colors = [Color4f::from(c0), Color4f::from(c1)];
    let grad = Gradient::new(Colors::new(&colors, None, TileMode::Clamp, None), Interpolation::default());
    shaders::linear_gradient((p0, p1), &grad, None)
}

// 穿過 pts 的平滑曲線（Catmull-Rom 轉三次貝茲）
fn smooth(pts: &[Point]) -> PathBuilder {
    let mut b = PathBuilder::new();
    b.move_to(pts[0]);
    for i in 0..pts.len() - 1 {
        let a = pts[i.saturating_sub(1)];
        let p = pts[i];
        let q = pts[i + 1];
        let e = pts[(i + 2).min(pts.len() - 1)];
        b.cubic_to((p.x + (q.x - a.x) / 6.0, p.y + (q.y - a.y) / 6.0), (q.x - (e.x - p.x) / 6.0, q.y - (e.y - p.y) / 6.0), q);
    }
    b
}

// 畫一張 size × size 的圖示；座標沿用 Mac 版的 1024 格線（方塊在 100～924），再整體放大到撐滿畫布
fn draw(size: u32) -> Vec<u8> {
    let mut surface = surfaces::raster_n32_premul((size as i32, size as i32)).unwrap();
    let c = surface.canvas();
    c.clear(Color::TRANSPARENT);
    let margin = (size as f32 / 32.0).max(1.0);
    let k = (size as f32 - margin * 2.0) / 824.0;
    c.translate((margin, margin));
    c.scale((k, k));
    c.translate((-100.0, -100.0));

    let body = Rect::from_xywh(100.0, 100.0, 824.0, 824.0);
    let rr = RRect::new_rect_xy(body, 185.0, 185.0);
    let mut bg = Paint::default();
    bg.set_anti_alias(true);
    bg.set_shader(gradient((0.0, 100.0), (0.0, 924.0), Color::from_rgb(0x1a, 0x25, 0x36), Color::from_rgb(0x07, 0x0a, 0x11)));
    c.draw_rrect(rr, &bg);

    c.save();
    c.clip_rrect(rr, None, true);
    // 右上角的青色光暈，同主視窗背景
    let colors = [Color4f::from(theme::with_alpha(theme::P_CORE, 0.22)), Color4f::from(theme::with_alpha(theme::P_CORE, 0.0))];
    let grad = Gradient::new(Colors::new(&colors, None, TileMode::Clamp, None), Interpolation::default());
    if let Some(sh) = shaders::radial_gradient(((800.0, 180.0), 620.0), &grad, None) {
        let mut p = Paint::default();
        p.set_shader(sh);
        c.draw_rect(body, &p);
    }
    // 淡格線；48 以下畫出來只剩雜點，省略
    if size > 48 {
        let mut grid = Paint::default();
        grid.set_anti_alias(true);
        grid.set_style(PaintStyle::Stroke);
        grid.set_stroke_width(3.0);
        grid.set_color(theme::with_alpha(Color::WHITE, 0.06));
        for i in 1..4 {
            let y = 100.0 + 824.0 * i as f32 / 4.0;
            c.draw_line((100.0, y), (924.0, y), &grid);
            let x = 100.0 + 824.0 * i as f32 / 4.0;
            c.draw_line((x, 100.0), (x, 924.0), &grid);
        }
    }

    // 效能核心的青色曲線：漸層填色＋光暈＋亮線，形狀同標題列圖示的折線
    let p_pts: Vec<Point> = [(100.0, 640.0), (250.0, 520.0), (390.0, 600.0), (560.0, 330.0), (700.0, 470.0), (850.0, 330.0)]
        .iter().map(|&(x, y)| Point::new(x, y)).collect();
    let mut area = smooth(&p_pts);
    area.line_to((850.0, 924.0));
    area.line_to((100.0, 924.0));
    area.close();
    let mut fill = Paint::default();
    fill.set_anti_alias(true);
    fill.set_shader(gradient((0.0, 300.0), (0.0, 924.0), theme::with_alpha(theme::P_CORE, 0.45), theme::with_alpha(theme::P_CORE, 0.0)));
    c.draw_path(&area.detach(), &fill);
    // 節能核心的橘色曲線（畫在青色填色之上、青線之下，才不會被填色染黃）
    let e_pts: Vec<Point> = [(100.0, 700.0), (230.0, 660.0), (360.0, 690.0), (480.0, 610.0), (600.0, 650.0), (730.0, 580.0), (850.0, 600.0)]
        .iter().map(|&(x, y)| Point::new(x, y)).collect();
    let mut e = Paint::default();
    e.set_anti_alias(true);
    e.set_style(PaintStyle::Stroke);
    e.set_stroke_cap(PaintCap::Round);
    e.set_stroke_join(PaintJoin::Round);
    // 小尺寸時線條加粗，否則縮到一兩個像素以下就糊掉
    let thick = if size <= 32 { 2.0 } else { 1.0 };
    e.set_stroke_width(16.0 * thick);
    e.set_color(theme::with_alpha(theme::E_CORE, 0.85));
    c.draw_path(&smooth(&e_pts).detach(), &e);

    let line = smooth(&p_pts).detach();
    let mut glow = Paint::default();
    glow.set_anti_alias(true);
    glow.set_style(PaintStyle::Stroke);
    glow.set_stroke_cap(PaintCap::Round);
    glow.set_stroke_join(PaintJoin::Round);
    glow.set_stroke_width(44.0);
    glow.set_color(theme::with_alpha(theme::P_CORE, 0.55));
    glow.set_mask_filter(MaskFilter::blur(BlurStyle::Normal, 22.0, None));
    c.draw_path(&line, &glow);
    let mut stroke = glow.clone();
    stroke.set_mask_filter(None);
    stroke.set_stroke_width(26.0 * thick);
    stroke.set_color(theme::P_CORE);
    c.draw_path(&line, &stroke);
    // 最新一點的亮點
    let mut dot = Paint::default();
    dot.set_anti_alias(true);
    dot.set_color(Color::WHITE);
    c.draw_circle((850.0, 330.0), 24.0 * thick, &dot);
    c.restore();

    // 外框細亮邊
    let mut edge = Paint::default();
    edge.set_anti_alias(true);
    edge.set_style(PaintStyle::Stroke);
    // 至少一個像素寬，小尺寸時才看得到
    edge.set_stroke_width((1.0 / k).max(4.0));
    edge.set_color(theme::with_alpha(Color::WHITE, 0.10));
    c.draw_rrect(rr.with_inset((2.0, 2.0)), &edge);

    surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap().as_bytes().to_vec()
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "OSView.ico".into());
    let images: Vec<(u32, Vec<u8>)> = SIZES.iter().map(|&s| (s, draw(s))).collect();
    // ICO 檔頭（6 位元組）＋每張 16 位元組的目錄，之後依序接 PNG 內容；寬高 256 在目錄裡寫 0
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (s, png) in &images {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        ico.extend_from_slice(&[dim, dim, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &images { ico.extend_from_slice(png); }
    std::fs::write(&out, ico).unwrap();
}
