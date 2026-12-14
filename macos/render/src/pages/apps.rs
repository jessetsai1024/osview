//! App 排行頁：依 CPU 能耗排序的 App 表（行程數、CPU、GPU、CPU 能耗、記憶體、磁碟讀寫、網路收送），讀不到的系統行程合計一列，
//! 下方是「網路用最多」「GPU 用最多」（這兩樣連 root 行程都讀得到）與「阻止睡眠」。資料來自 proc_pid_rusage，每秒更新
//! （網路來自 nettop，約每 5 秒）；只讀得到自己的行程。

use osview_model::{AppUsage, AppsSample, SleepBlocker, Snapshot};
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
pub fn draw(c: &skia_safe::Canvas, a: Rect, s: &Snapshot, apps: &AppsSample) {
    let y = pagekit::header(c, a, "App 排行", &format!("你的行程 {}／{} 個　·　每秒更新（網路約每 5 秒）", apps.readable, apps.total));

    // 底部三欄（網路、GPU、阻止睡眠）各列 MEM_ROWS 個，上面一行說明
    let bottom_h = MEM_ROWS as f32 * 24.0 + 24.0;
    let note_h = 26.0;
    let table_bottom = a.bottom - bottom_h - 24.0 - note_h;

    // 欄位：名稱靠左，其他靠右對齊在各自的右緣
    let w = a.width();
    let x_net = a.right;
    let x_disk = a.right - 0.165 * w;
    let x_mem = x_disk - 0.165 * w;
    let x_energy_text = x_mem - 0.09 * w;
    let x_energy_bar = (x_energy_text - 0.15 * w, x_energy_text - 0.075 * w);
    let x_gpu = x_energy_bar.0 - 0.03 * w;
    let x_cpu = x_gpu - 0.07 * w;
    let x_procs = x_cpu - 0.065 * w;
    let name_w = x_procs - 0.045 * w - a.left;
    let head = |t: &str, x: f32, align: TextAlign| gfx::text(c, t, x, y, 12.0, theme::TEXT_DIM, Face::Ui, align);
    head("App", a.left, TextAlign::Left);
    head("行程", x_procs, TextAlign::Right);
    head("CPU", x_cpu, TextAlign::Right);
    head("GPU", x_gpu, TextAlign::Right);
    head("CPU 能耗", x_energy_text, TextAlign::Right);
    head("記憶體", x_mem, TextAlign::Right);
    head("磁碟 每秒讀／寫", x_disk, TextAlign::Right);
    head("網路 每秒收／送", x_net, TextAlign::Right);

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
        mono(c, &pair_text(app.disk_read_bps, app.disk_write_bps), x_disk, ry, theme::TEXT_SOFT);
        let net_color = if app.net_in_bps + app.net_out_bps > 0.0 { theme::TEXT_SOFT } else { theme::TEXT_DIM };
        mono(c, &pair_text(app.net_in_bps, app.net_out_bps), x_net, ry, net_color);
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

    // 說明一行
    let note = format!(
        "CPU 100% = 一顆核心、GPU 100% = 整顆 GPU；CPU 能耗只算 CPU（估計），讀得到的合計 {}；root 與其他使用者的行程讀不到 CPU 細節",
        energy_text(apps.energy_total_w)
    );
    gfx::text(c, &ellipsize(&note, 11.0, Face::Ui, a.width()), a.left, a.bottom - bottom_h - note_h - 4.0, 11.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);

    // 底部三欄：網路用最多、GPU 用最多、阻止睡眠（記憶體表格裡已經有，所以底部換成表格看不到的系統行程網路）
    let bottom_top = a.bottom - bottom_h;
    let gap = 28.0;
    let col_w = (a.width() - gap * 2.0) / 3.0;
    let total = |a: &AppUsage| a.net_in_bps + a.net_out_bps;
    // 每秒不到 1 KB 的不列：字樣會是「0 KB / 0 KB」，排在清單上反而奇怪
    let mut by_net: Vec<&AppUsage> = apps.apps.iter().filter(|a| total(a) >= 1024.0).collect();
    by_net.sort_by(|x, y| total(y).total_cmp(&total(x)));
    let net_rows: Vec<(String, f32, String)> =
        by_net.iter().take(MEM_ROWS).map(|a| (a.name.clone(), total(a) as f32, pair_text(a.net_in_bps, a.net_out_bps))).collect();
    bar_list(c, a.left, bottom_top, col_w, "網路用最多（含系統行程，收／送）", &net_rows, theme::NETWORK, "目前沒有 App 在用網路");
    let mut by_gpu: Vec<&AppUsage> = apps.apps.iter().filter(|a| a.gpu_percent >= 0.05).collect();
    by_gpu.sort_by(|x, y| y.gpu_percent.total_cmp(&x.gpu_percent));
    let gpu_rows: Vec<(String, f32, String)> =
        by_gpu.iter().take(MEM_ROWS).map(|a| (a.name.clone(), a.gpu_percent, gpu_text(a.gpu_percent))).collect();
    bar_list(c, a.left + col_w + gap, bottom_top, col_w, "GPU 用最多（含系統行程）", &gpu_rows, theme::GPU, "目前沒有 App 在用 GPU");
    sleep_list(c, a.left + (col_w + gap) * 2.0, bottom_top, col_w, &s.sleep_blockers, s.idle_seconds);
}

/// 【行為】表格裡一對速率的字樣：「12.3 MB / 348 KB」（每秒寫在欄位標題，這裡省掉「/s」好讓兩欄不擠在一起）。
pub fn pair_text(a_bps: f64, b_bps: f64) -> String {
    let short = |v: f64| format::rate(v).trim_end_matches("/s").to_string();
    format!("{} / {}", short(a_bps), short(b_bps))
}

/// 【行為】擋睡眠多久的字樣：「12 秒」「5 分」「2 小時 05 分」。
pub fn duration_text(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 { format!("{s} 秒") } else if s < 3600 { format!("{} 分", s / 60) } else { format!("{} 小時 {:02} 分", s / 3600, s % 3600 / 60) }
}

/// 畫「阻止睡眠」一欄：標題右邊是閒置多久（未滿 1 分鐘寫「有人在用」），每個斷言一列 App 名稱與擋了多久，
/// 下面一行擋的種類與原因；沒有時寫「沒有 App 在阻止睡眠」。
fn sleep_list(c: &skia_safe::Canvas, left: f32, top: f32, width: f32, list: &[SleepBlocker], idle: Option<f64>) {
    gfx::label(c, "阻止睡眠", left, top, 12.0, theme::TEXT_DIM);
    // 標題右邊寫多久沒人碰電腦，一起看就知道電腦為什麼沒睡
    if let Some(secs) = idle {
        let t = if secs < 60.0 { "有人在用".to_string() } else { format!("已閒置 {}", duration_text(secs)) };
        gfx::text(c, &t, left + width, top, 12.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Right);
    }
    if list.is_empty() {
        gfx::text(c, "沒有 App 在阻止睡眠", left, top + 24.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        return;
    }
    for (i, b) in list.iter().take(MEM_ROWS / 2).enumerate() {
        let y = top + 24.0 + i as f32 * 48.0;
        let dur = b.seconds.map_or(String::new(), duration_text);
        let dw = gfx::measure(&dur, 12.0, Face::Ui);
        let face = gfx::face_for(&b.app, false);
        gfx::text(c, &ellipsize(&b.app, 13.0, face, width - dw - 12.0), left, y, 13.0, theme::WARN, face, TextAlign::Left);
        gfx::text(c, &dur, left + width, y + 1.0, 12.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Right);
        let detail = if b.reason.is_empty() { b.kind.clone() } else { format!("{}：{}", b.kind, b.reason) };
        gfx::text(c, &ellipsize(&detail, 11.0, Face::Ui, width), left, y + 20.0, 11.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    }
    if list.len() > MEM_ROWS / 2 {
        gfx::text(c, &format!("還有 {} 個", list.len() - MEM_ROWS / 2), left, top + 24.0 + (MEM_ROWS / 2) as f32 * 48.0, 11.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
    }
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
    // 數值欄寬度跟著最長的字（網路那欄是「12.3 MB / 348 KB」），至少 64
    let value_w = rows.iter().map(|r| gfx::measure(&r.2, 12.0, gfx::face_for(&r.2, false))).fold(0.0f32, f32::max).max(56.0) + 8.0;
    for (i, (name, v, text)) in rows.iter().enumerate() {
        let ry = top + 24.0 + i as f32 * 24.0;
        let face = gfx::face_for(name, false);
        gfx::text(c, &ellipsize(name, 12.0, face, label_w - 8.0), left, ry, 12.0, theme::TEXT_SOFT, face, TextAlign::Left);
        let track = Rect::new(left + label_w, ry + 4.0, (right - value_w).max(left + label_w + 12.0), ry + 12.0);
        gfx::fill_round(c, track, 4.0, with_alpha(theme::WHITE, 0.05));
        let k = (v / max).clamp(0.0, 1.0);
        gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * k).max(4.0), track.bottom), 4.0, color);
        gfx::text(c, text, right, ry, 12.0, theme::TEXT, gfx::face_for(text, false), TextAlign::Right);
    }
}
