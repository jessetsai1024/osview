//! 磁碟頁：某一顆實體磁碟的使用中時間曲線、讀寫速率曲線（讀實線、寫虛線）、統計數字與規格表。
//! 對應 C# 版 DiskPage.cs。

use osview_core::{keys, DiskSample, Snapshot};
use skia_safe::{Canvas, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 【行為】畫 disk 這顆磁碟的整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, disk: &DiskSample, frac: f32) {
    let d = s.static_info.details.get().and_then(|x| x.disks.get(&disk.index));
    let title = if !disk.letters.is_empty() { format!("磁碟 {} ({})", disk.index, disk.letters) } else { format!("磁碟 {}", disk.index) };
    let sub = d.map(|x| x.model.clone().unwrap_or_else(|| x.disk_type.clone())).unwrap_or_default();
    let y = pagekit::header(c, a, &title, &sub);

    let dash = || "—".to_string();
    let yes_no = |b: bool| if b { "是" } else { "否" }.to_string();
    let spec: Vec<(String, String)> = vec![
        ("容量".to_string(), d.and_then(|x| x.size).map_or_else(dash, capacity)),
        ("已格式化".to_string(), d.and_then(|x| x.formatted).map_or_else(dash, capacity)),
        ("系統磁碟".to_string(), d.map_or_else(dash, |x| yes_no(x.is_system))),
        ("分頁檔".to_string(), d.map_or_else(dash, |x| yes_no(x.has_page_file))),
        ("類型".to_string(), d.map_or_else(dash, |x| x.disk_type.clone())),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = 52f32.max(spec_h);
    let charts_bottom = a.bottom - bottom_h - 24.0;
    let avail = charts_bottom - y - 22.0 - 18.0 - 22.0;
    let h1 = avail * 0.56;
    let h2 = avail - h1;

    // 使用中時間
    let cy = pagekit::label_row(c, a.left, a.right, y, &format!("使用中時間（過去 {}）", format::window(s.window_seconds)), "100%");
    let inner = pagekit::chart_card(c, Rect::new(a.left, cy, a.right, cy + h1), theme::DISK, disk.active / 100.0, 4, 10, 10.0);
    gfx::series(c, inner, s.history(&keys::disk_active(disk.index)), 100.0, theme::DISK, frac, SeriesStyle::default());

    // 傳輸速率
    let read = s.history(&keys::disk_read(disk.index));
    let write = s.history(&keys::disk_write(disk.index));
    let peak = max_of(read).max(max_of(write));
    let scale = format::nice_max(peak, 1024.0 * 1024.0) as f32;
    let ty = cy + h1 + 18.0;
    let mut lx = a.left + gfx::label(c, "磁碟傳輸速率", a.left, ty, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, ty, theme::DISK, "讀取", 12.0);
    pagekit::legend(c, lx, ty, theme::DISK_WRITE, "寫入（虛線）", 12.0);
    gfx::text(c, &format::rate(scale as f64), a.right, ty, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let intensity = (disk.read_bps.max(disk.write_bps) / scale as f64).min(1.0) as f32 * 0.6;
    let inner2 = pagekit::chart_card(c, Rect::new(a.left, ty + 22.0, a.right, ty + 22.0 + h2), theme::DISK, intensity, 4, 10, 10.0);
    gfx::series(c, inner2, read, scale, theme::DISK, frac, SeriesStyle::default());
    gfx::series(c, inner2, write, scale, theme::DISK_WRITE, frac, SeriesStyle { fill: false, dashed: true, ..SeriesStyle::default() });

    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let items = [
        StatItem::new("使用中時間", format!("{:.0}%", disk.active)).glow(Some(with_alpha(theme::DISK, 0.5))),
        StatItem::new("平均回應時間", format!("{:.1} ms", disk.avg_response_ms)),
        StatItem::new("讀取速度", format::rate(disk.read_bps)).color(theme::DISK),
        StatItem::new("寫入速度", format::rate(disk.write_bps)).color(theme::DISK_WRITE),
    ];
    pagekit::stat_grid(c, a.left, bottom_top + (bottom_h - 52.0) / 2.0, spec_box.left - 32.0 - a.left, 4, 66.0, &items, 24.0);
}

// 容量字樣：1 TB 以上用 TB（一位小數），否則 GB（整數）。
fn capacity(bytes: u64) -> String {
    let gb = bytes as f64 / 1024.0 / 1024.0 / 1024.0;
    if gb >= 1024.0 { format!("{:.1} TB", gb / 1024.0) } else { format!("{:.0} GB", gb) }
}

// 歷史曲線的最大值（略過 NaN）；沒有曲線時是 0。
fn max_of(h: Option<&[f32]>) -> f64 {
    h.map_or(0.0, |h| h.iter().filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64)))
}
