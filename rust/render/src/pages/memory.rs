//! 記憶體頁：使用量曲線、記憶體組成長條（使用中／已修改／待命／可用）、統計數字與規格表。
//! 對應 C# 版 MemoryPage.cs。

use osview_core::{keys, MemorySample, Snapshot};
use skia_safe::gradient::{shaders, Colors, Gradient, Interpolation};
use skia_safe::{Canvas, Color, Color4f, ClipOp, Paint, PaintStyle, Rect, TileMode};

use crate::format;
use crate::gfx::{self, SeriesStyle};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha};

const IN_USE_TOP: Color = Color::from_rgb(0xc6, 0xa6, 0xff);
const IN_USE_BOTTOM: Color = Color::from_rgb(0x8f, 0x63, 0xf0);

/// 【行為】在 a 內畫整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, frac: f32) {
    let m = &s.memory;
    let details = s.static_info.details.get().and_then(|d| d.memory.as_ref());
    let mut sub = format!("{:.1} GB", s.static_info.installed_memory as f64 / 1024.0 / 1024.0 / 1024.0);
    if let Some(t) = details.and_then(|d| d.memory_type.as_deref()) {
        sub.push(' ');
        sub.push_str(t);
    }
    let y = pagekit::header(c, a, "記憶體", &sub);

    let dash = || "—".to_string();
    let spec: Vec<(String, String)> = vec![
        ("速度".to_string(), details.and_then(|d| d.speed_mts).map_or_else(dash, |sp| format!("{} MT/s", sp))),
        (
            "已使用的插槽".to_string(),
            match details.and_then(|d| d.slots_used) {
                Some(used) => match details.and_then(|d| d.slots_total) {
                    Some(tot) if tot > 0 => format!("{} / {}", used, tot),
                    _ => format!("{}", used),
                },
                None => dash(),
            },
        ),
        ("外型規格".to_string(), details.and_then(|d| d.form_factor.clone()).unwrap_or_else(dash)),
        ("硬體保留".to_string(), details.map_or_else(dash, |d| format!("{:.0} MB", d.hardware_reserved as f64 / 1024.0 / 1024.0))),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = (2.0 * 52.0 + 14.0f32).max(spec_h);
    let comp_h = 96.0;
    let chart_bottom = a.bottom - bottom_h - 24.0 - comp_h - 18.0;

    // 使用量曲線
    let cy = pagekit::label_row(c, a.left, a.right, y, &format!("記憶體使用量（過去 {}）", format::window(s.window_seconds)), &format::bytes(m.total));
    let card = Rect::new(a.left, cy, a.right, chart_bottom);
    let inner = pagekit::chart_card(c, card, theme::MEMORY, m.percent() / 100.0, 4, 10, 10.0);
    gfx::series(c, inner, s.history(keys::MEMORY_PERCENT), 100.0, theme::MEMORY, frac, SeriesStyle::default());

    // 組成長條
    let by = chart_bottom + 18.0;
    gfx::label(c, "記憶體組成", a.left, by, 12.0, theme::TEXT_DIM);
    let bar = Rect::new(a.left, by + 22.0, a.right, by + 22.0 + 38.0);
    draw_composition(c, bar, m);
    let mut lx = a.left;
    let ly = bar.bottom + 12.0;
    lx = pagekit::legend(c, lx, ly, theme::MEMORY, &format!("使用中 {}", format::bytes(m.in_use)), 12.0);
    lx = pagekit::legend(c, lx, ly, theme::WARN, &format!("已修改 {}", format::bytes(m.modified)), 12.0);
    lx = pagekit::legend(c, lx, ly, with_alpha(theme::MEMORY, 0.4), &format!("待命 {}", format::bytes(m.standby)), 12.0);
    pagekit::legend(c, lx, ly, with_alpha(theme::WHITE, 0.15), &format!("可用 {}", format::bytes(m.free)), 12.0);

    // 底部統計與規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let items = [
        StatItem::new("使用中", format::bytes(m.in_use)).glow(Some(with_alpha(theme::MEMORY, 0.6))),
        StatItem::new("可用", format::bytes(m.available)),
        StatItem::new("已認可", format!("{} / {} GB", format::gb(m.committed), format::gb(m.commit_limit))),
        StatItem::new("已快取", format::bytes(m.cached)),
        StatItem::new("分頁集區", format::bytes(m.paged_pool)),
        StatItem::new("非分頁集區", format::bytes(m.non_paged_pool)),
    ];
    pagekit::stat_grid(c, a.left, bottom_top + (bottom_h - 118.0) / 2.0, spec_box.left - 32.0 - a.left, 3, 66.0, &items, 24.0);
}

// 畫記憶體組成長條：使用中（漸層加光暈）、已修改、待命（淡紫底加斜線），可用的部分留空。
fn draw_composition(c: &Canvas, bar: Rect, m: &MemorySample) {
    gfx::fill_round(c, bar, 8.0, theme::CARD_FILL);
    let total = m.total.max(1) as f64;
    let w_use = (bar.width() as f64 * m.in_use as f64 / total) as f32;
    let w_mod = (bar.width() as f64 * m.modified as f64 / total) as f32;
    let w_stb = (bar.width() as f64 * m.standby as f64 / total) as f32;

    c.save();
    gfx::clip_round(c, bar, 8.0);

    let r_use = Rect::new(bar.left, bar.top, bar.left + w_use, bar.bottom);
    let mut glow = Paint::default();
    glow.set_color(with_alpha(theme::MEMORY, 0.7));
    glow.set_mask_filter(gfx::blur(8.0));
    glow.set_anti_alias(true);
    c.draw_rect(r_use, &glow);
    let colors = [Color4f::from(IN_USE_TOP), Color4f::from(IN_USE_BOTTOM)];
    let grad = Gradient::new(Colors::new(&colors, None, TileMode::Clamp, None), Interpolation::default());
    if let Some(shader) = shaders::linear_gradient(((0.0, bar.top), (0.0, bar.bottom)), &grad, None) {
        let mut p = Paint::default();
        p.set_shader(shader);
        p.set_anti_alias(true);
        c.draw_rect(r_use, &p);
    }

    let r_mod = Rect::new(r_use.right, bar.top, r_use.right + w_mod, bar.bottom);
    let mut p = Paint::default();
    p.set_color(theme::WARN);
    c.draw_rect(r_mod, &p);

    // 待命：淡紫底加斜線，表示「還在快取、隨時可收回」
    let r_stb = Rect::new(r_mod.right, bar.top, r_mod.right + w_stb, bar.bottom);
    let mut p = Paint::default();
    p.set_color(with_alpha(theme::MEMORY, 0.18));
    c.draw_rect(r_stb, &p);
    c.save();
    c.clip_rect(r_stb, ClipOp::Intersect, false);
    let mut hatch = Paint::default();
    hatch.set_color(with_alpha(theme::MEMORY, 0.35));
    hatch.set_style(PaintStyle::Stroke);
    hatch.set_stroke_width(4.0);
    hatch.set_anti_alias(true);
    let mut x = r_stb.left - bar.height();
    while x < r_stb.right {
        c.draw_line((x, bar.bottom), (x + bar.height(), bar.top), &hatch);
        x += 12.0;
    }
    c.restore();

    c.restore();
    gfx::stroke_round(c, bar, 8.0, with_alpha(theme::MEMORY, 0.4), 1.0);
}
