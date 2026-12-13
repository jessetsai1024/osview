//! App 排行頁：依 CPU 能耗排序的 App 表（行程數、CPU、GPU、CPU 能耗、記憶體、磁碟讀寫），讀不到的系統行程合計一列，
//! 下方是「記憶體用最多」「GPU 用最多」（GPU 連 root 行程都讀得到）與說明表。資料來自 proc_pid_rusage，每秒更新；只讀得到自己的行程。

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
        ("GPU 使用率".to_string(), "100% = 整顆 GPU".to_string()),
        ("CPU 能耗".to_string(), "只算 CPU（估計）".to_string()),
        ("讀得到的合計".to_string(), energy_text(apps.energy_total_w)),
        ("讀不到".to_string(), "root 與其他使用者的行程".to_string()),
        ("資料來源".to_string(), "rusage、GPU 用戶端".to_string()),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = f32::max(MEM_ROWS as f32 * 24.0 + 24.0, spec_h);
    let table_bottom = a.bottom - bottom_h - 24.0;

    // 欄位：名稱靠左，其他靠右對齊在各自的右緣
    let w = a.width();
    let x_disk = a.right;
    let x_mem = a.right - 0.17 * w;
    let x_energy_text = a.right - 0.27 * w;
    let x_energy_bar = (x_energy_text - 0.2 * w, x_energy_text - 0.095 * w);
    let x_gpu = x_energy_bar.0 - 0.03 * w;
    let x_cpu = x_gpu - 0.075 * w;
    let x_procs = x_cpu - 0.075 * w;
    let name_w = x_procs - 0.05 * w - a.left;
    let head = |t: &str, x: f32, align: TextAlign| gfx::text(c, t, x, y, 12.0, theme::TEXT_DIM, Face::Ui, align);
    head("App", a.left, TextAlign::Left);
    head("行程", x_procs, TextAlign::Right);
    head("CPU", x_cpu, TextAlign::Right);
    head("GPU", x_gpu, TextAlign::Right);
    head("CPU 能耗", x_energy_text, TextAlign::Right);
    head("記憶體", x_mem, TextAlign::Right);
    head("磁碟 讀／寫", x_disk, TextAlign::Right);

    let rows_top = y + 22.0;
    // 最後一列留給「系統與其他使用者」；表格只列讀得到 CPU 的（自己的）App，只有 GPU 的系統行程列在下面「GPU 用最多」
    let max_rows = (((table_bottom - rows_top) / ROW_H).floor() as usize).saturating_sub(1);
    let shown: Vec<&AppUsage> = apps.apps.iter().filter(|a| a.cpu_known).take(max_rows).collect();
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
        mono(c, &gpu_text(app.gpu_percent), x_gpu, ry, if app.gpu_percent >= 0.05 { theme::GPU } else { theme::TEXT_DIM });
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

    // 底部：記憶體用最多、GPU 用最多、說明
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let right = spec_box.left - 32.0;
    let col_w = (right - a.left - 28.0) / 2.0;
    let mut by_mem: Vec<&AppUsage> = apps.apps.iter().filter(|a| a.cpu_known).collect();
    by_mem.sort_by(|x, y| y.memory.cmp(&x.memory));
    let mem_rows: Vec<(String, f32, String)> =
        by_mem.iter().take(MEM_ROWS).map(|a| (a.name.clone(), a.memory as f32, format::bytes(a.memory))).collect();
    bar_list(c, a.left, bottom_top, col_w, "記憶體用最多", &mem_rows, theme::MEMORY, "");
    let mut by_gpu: Vec<&AppUsage> = apps.apps.iter().filter(|a| a.gpu_percent >= 0.05).collect();
    by_gpu.sort_by(|x, y| y.gpu_percent.total_cmp(&x.gpu_percent));
    let gpu_rows: Vec<(String, f32, String)> =
        by_gpu.iter().take(MEM_ROWS).map(|a| (a.name.clone(), a.gpu_percent, gpu_text(a.gpu_percent))).collect();
    bar_list(c, a.left + col_w + 28.0, bottom_top, col_w, "GPU 用最多（含系統行程）", &gpu_rows, theme::GPU, "目前沒有 App 在用 GPU");
}

/// 【行為】GPU 使用率字樣：0.05% 以下寫「0%」，10% 以下一位小數，以上整數。
pub fn gpu_text(p: f32) -> String {
    if p < 0.05 { "0%".to_string() } else if p < 10.0 { format!("{p:.1}%") } else { format!("{p:.0}%") }
}

/// 畫一欄「標題＋名稱、橫條、數值」的排行；rows 是（名稱, 數值, 字樣），橫條依最大值比例。空的時候寫 empty。
fn bar_list(c: &skia_safe::Canvas, left: f32, top: f32, width: f32, title: &str, rows: &[(String, f32, String)], color: skia_safe::Color, empty: &str) {
    gfx::label(c, title, left, top, 12.0, theme::TEXT_DIM);
    if rows.is_empty() {
        gfx::text(c, empty, left, top + 24.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        return;
    }
    let max = rows.iter().map(|r| r.1).fold(0.0f32, f32::max).max(f32::MIN_POSITIVE);
    let label_w = width * 0.42;
    let right = left + width;
    for (i, (name, v, text)) in rows.iter().enumerate() {
        let ry = top + 24.0 + i as f32 * 24.0;
        let face = gfx::face_for(name, false);
        gfx::text(c, &ellipsize(name, 12.0, face, label_w - 8.0), left, ry, 12.0, theme::TEXT_SOFT, face, TextAlign::Left);
        let track = Rect::new(left + label_w, ry + 4.0, right - 64.0, ry + 12.0);
        gfx::fill_round(c, track, 4.0, with_alpha(theme::WHITE, 0.05));
        let k = (v / max).clamp(0.0, 1.0);
        gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * k).max(4.0), track.bottom), 4.0, color);
        gfx::text(c, text, right, ry, 12.0, theme::TEXT, gfx::face_for(text, false), TextAlign::Right);
    }
}
