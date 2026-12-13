//! App 排行頁：依 CPU 能耗排序的 App 表（行程數、CPU、CPU 能耗、記憶體、磁碟讀寫），讀不到的系統行程合計一列，
//! 下方是「記憶體用最多」與說明表。資料來自 proc_pid_rusage，每秒更新；只讀得到自己的行程。

use osview_model::{AppUsage, AppsSample, Snapshot};
use skia_safe::Rect;

use crate::format;
use crate::gfx::{self, TextAlign};
use crate::pagekit::{self, ellipsize};
use crate::theme::{self, with_alpha, Face};

/// 這頁的代表色。
pub const COLOR: skia_safe::Color = theme::POWER;
const ROW_H: f32 = 26.0;
const MEM_ROWS: usize = 6;

/// 【行為】CPU 能耗字樣：0.1 W 以上同 format::watts，以下用毫瓦（「21 mW」），0 寫「0 mW」。
pub fn energy_text(w: f32) -> String {
    if w >= 0.1 { format::watts(Some(w)) } else { format!("{:.0} mW", w * 1000.0) }
}

/// 【行為】畫 App 排行整頁。
pub fn draw(c: &skia_safe::Canvas, a: Rect, _s: &Snapshot, apps: &AppsSample) {
    let y = pagekit::header(c, a, "App 排行", &format!("你的行程 {}／{} 個　·　每秒更新", apps.readable, apps.total));

    let spec: Vec<(String, String)> = vec![
        ("CPU 使用率".to_string(), "100% = 一顆核心".to_string()),
        ("CPU 能耗".to_string(), "只算 CPU（估計）".to_string()),
        ("讀得到的合計".to_string(), energy_text(apps.energy_total_w)),
        ("讀不到".to_string(), "root 與其他使用者的行程".to_string()),
        ("資料來源".to_string(), "proc_pid_rusage".to_string()),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = f32::max(MEM_ROWS as f32 * 24.0 + 24.0, spec_h);
    let table_bottom = a.bottom - bottom_h - 24.0;

    // 欄位：名稱靠左，其他靠右對齊在各自的右緣
    let w = a.width();
    let x_disk = a.right;
    let x_mem = a.right - 0.17 * w;
    let x_energy_text = a.right - 0.28 * w;
    let x_energy_bar = (x_energy_text - 0.24 * w, x_energy_text - 0.105 * w);
    let x_cpu = x_energy_bar.0 - 0.03 * w;
    let x_procs = x_cpu - 0.085 * w;
    let name_w = x_procs - 0.06 * w - a.left;
    let head = |t: &str, x: f32, align: TextAlign| gfx::text(c, t, x, y, 12.0, theme::TEXT_DIM, Face::Ui, align);
    head("App", a.left, TextAlign::Left);
    head("行程", x_procs, TextAlign::Right);
    head("CPU", x_cpu, TextAlign::Right);
    head("CPU 能耗", x_energy_text, TextAlign::Right);
    head("記憶體", x_mem, TextAlign::Right);
    head("磁碟 讀／寫", x_disk, TextAlign::Right);

    let rows_top = y + 22.0;
    // 最後一列留給「系統與其他使用者」
    let max_rows = (((table_bottom - rows_top) / ROW_H).floor() as usize).saturating_sub(1);
    let shown: Vec<&AppUsage> = apps.apps.iter().take(max_rows).collect();
    let emax = shown.iter().map(|a| a.energy_w).fold(0.0f32, f32::max).max(0.01);
    let mono = |c: &skia_safe::Canvas, t: &str, x: f32, ry: f32, color| gfx::text(c, t, x, ry, 13.0, color, gfx::face_for(t, false), TextAlign::Right);
    for (i, app) in shown.iter().enumerate() {
        let ry = rows_top + i as f32 * ROW_H;
        if i % 2 == 0 {
            gfx::fill_round(c, Rect::new(a.left - 8.0, ry - 4.0, a.right + 8.0, ry + ROW_H - 4.0), 6.0, with_alpha(theme::WHITE, 0.025));
        }
        let name = ellipsize(&app.name, 13.0, gfx::face_for(&app.name, false), name_w);
        gfx::text(c, &name, a.left, ry, 13.0, theme::TEXT_STRONG, gfx::face_for(&app.name, false), TextAlign::Left);
        mono(c, &app.processes.to_string(), x_procs, ry, theme::TEXT_SOFT);
        mono(c, &format!("{:.1}%", app.cpu_percent), x_cpu, ry, theme::TEXT);
        let track = Rect::new(x_energy_bar.0, ry + 5.0, x_energy_bar.1, ry + 11.0);
        gfx::fill_round(c, track, 3.0, with_alpha(theme::WHITE, 0.05));
        let k = (app.energy_w / emax).clamp(0.0, 1.0);
        if k > 0.0 {
            gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * k).max(3.0), track.bottom), 3.0, COLOR);
        }
        mono(c, &energy_text(app.energy_w), x_energy_text, ry, theme::TEXT);
        mono(c, &format::bytes(app.memory), x_mem, ry, theme::TEXT_SOFT);
        mono(c, &format!("{} / {}", format::rate(app.disk_read_bps), format::rate(app.disk_write_bps)), x_disk, ry, theme::TEXT_SOFT);
    }
    // 清單空的時候先寫一行提示，系統列往下一列
    let used_rows = if shown.is_empty() { 1 } else { shown.len() };
    let oy = rows_top + used_rows as f32 * ROW_H;
    if shown.is_empty() {
        gfx::text(c, "目前沒有讀得到的 App", a.left, rows_top, 13.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    }
    gfx::text(c, "系統與其他使用者（讀不到細節）", a.left, oy + 4.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    let others = apps.others_cpu_percent.map_or("—".to_string(), |p| format!("{p:.1}%"));
    mono(c, &others, x_cpu, oy + 4.0, theme::TEXT_DIM);

    // 底部：記憶體用最多、說明
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    gfx::label(c, "記憶體用最多", a.left, bottom_top, 12.0, theme::TEXT_DIM);
    let mut by_mem: Vec<&AppUsage> = apps.apps.iter().collect();
    by_mem.sort_by(|x, y| y.memory.cmp(&x.memory));
    let mmax = by_mem.first().map_or(1, |a| a.memory.max(1)) as f32;
    let right = spec_box.left - 32.0;
    let label_w = (right - a.left) * 0.38;
    for (i, app) in by_mem.iter().take(MEM_ROWS).enumerate() {
        let ry = bottom_top + 24.0 + i as f32 * 24.0;
        let face = gfx::face_for(&app.name, false);
        gfx::text(c, &ellipsize(&app.name, 12.0, face, label_w - 8.0), a.left, ry, 12.0, theme::TEXT_SOFT, face, TextAlign::Left);
        let track = Rect::new(a.left + label_w, ry + 4.0, right - 76.0, ry + 12.0);
        gfx::fill_round(c, track, 4.0, with_alpha(theme::WHITE, 0.05));
        let k = (app.memory as f32 / mmax).clamp(0.0, 1.0);
        gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * k).max(4.0), track.bottom), 4.0, theme::MEMORY);
        let v = format::bytes(app.memory);
        gfx::text(c, &v, right, ry, 12.0, theme::TEXT, gfx::face_for(&v, false), TextAlign::Right);
    }
}
