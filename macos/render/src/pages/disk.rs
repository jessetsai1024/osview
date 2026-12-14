//! 磁碟頁：某一顆實體磁碟的使用中時間曲線、讀寫速率曲線（讀實線、寫虛線）、統計數字與規格表。
//! 從 Windows Rust 版的 DiskPage 移植；規格表換成 Mac 讀得到的容量、已使用、可用與 SSD 溫度。
//! 這顆磁碟是 Time Machine 的目的地時，規格表多一行備份狀態（備份中幾成，或上次備份時間）。

use osview_model::{keys, DiskSample, Snapshot, TimeMachineInfo};
use skia_safe::{Canvas, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 【行為】磁碟種類的白話：內建 SSD 寫「SSD（內建）」，外接寫「外接磁碟」。
pub fn kind_text(d: &DiskSample) -> String {
    if d.internal { "SSD（內建）".to_string() } else { "外接磁碟".to_string() }
}

/// 【行為】Time Machine 一行：備份中寫「備份中 42%（複製中，已複製 460 MB）」（還算不出百分比時只寫階段），
///   沒在備份寫「上次 18:25（3 小時前）」，從沒備份過寫「還沒備份過」。
pub fn tm_text(tm: &TimeMachineInfo) -> String {
    if tm.running {
        let phase = tm.phase.as_deref().map(phase_name).unwrap_or("進行中");
        let copied = tm.copied_bytes.filter(|b| *b > 0).map_or(String::new(), |b| format!("，已複製 {}", format::bytes(b)));
        return match tm.percent {
            Some(p) => format!("備份中 {p:.0}%（{phase}{copied}）"),
            None => format!("備份中（{phase}{copied}）"),
        };
    }
    match tm.last_backup {
        Some(t) => format!("上次 {}（{}）", clock_text(t), ago_text(t)),
        None => "還沒備份過".to_string(),
    }
}

/// backupd 的階段名稱換成白話；不認得的照原樣。
fn phase_name(p: &str) -> &str {
    match p {
        "Starting" | "Preparing" | "PreparingSourceVolumes" | "MountingBackupVol" => "準備中",
        "FindingChanges" | "Scanning" => "找出變更",
        "Copying" => "複製中",
        "ThinningPreBackup" | "ThinningPostBackup" | "DeletingOldBackups" => "清理舊備份",
        "Finishing" | "HealthCheckFsck" => "收尾中",
        other => other,
    }
}

/// 時間的本地「HH:MM」；不是今天時前面加「M/D」。
fn clock_text(t: std::time::SystemTime) -> String {
    let local = |t: std::time::SystemTime| {
        let secs = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&secs, &mut tm) };
        tm
    };
    let (then, now) = (local(t), local(std::time::SystemTime::now()));
    let hm = format!("{:02}:{:02}", then.tm_hour, then.tm_min);
    if (then.tm_year, then.tm_yday) == (now.tm_year, now.tm_yday) { hm } else { format!("{}/{} {hm}", then.tm_mon + 1, then.tm_mday) }
}

/// 「剛剛」「12 分鐘前」「3 小時前」「2 天前」。
fn ago_text(t: std::time::SystemTime) -> String {
    let s = std::time::SystemTime::now().duration_since(t).map_or(0, |d| d.as_secs());
    match s {
        0..60 => "剛剛".to_string(),
        60..3600 => format!("{} 分鐘前", s / 60),
        3600..86400 => format!("{} 小時前", s / 3600),
        _ => format!("{} 天前", s / 86400),
    }
}

/// 「約 9 分鐘」；不到 1 分鐘寫「不到 1 分鐘」。
fn minutes_text(secs: f64) -> String {
    if secs < 60.0 { "不到 1 分鐘".to_string() } else { format!("約 {:.0} 分鐘", secs / 60.0) }
}

/// 【行為】畫 disk 這顆磁碟的整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, disk: &DiskSample, frac: f32) {
    let sub = if disk.model.is_empty() { kind_text(disk) } else { disk.model.clone() };
    let y = pagekit::header(c, a, &format!("磁碟 {}", disk.index), &sub);

    let dash = || "—".to_string();
    let mut spec: Vec<(String, String)> = vec![
        ("容量".to_string(), format::capacity(disk.capacity)),
        ("已使用".to_string(), disk.volume_used.map_or_else(dash, format::capacity)),
        ("可用".to_string(), disk.volume_free.map_or_else(dash, format::capacity)),
        ("類型".to_string(), kind_text(disk)),
    ];
    if disk.internal {
        spec.push(("SSD 溫度".to_string(), format::temp1(disk.temp)));
    }
    if let Some(tm) = s.time_machine.as_ref().filter(|t| t.disk_index == Some(disk.index)) {
        spec.push(("Time Machine".to_string(), tm_text(tm)));
        if let Some(r) = tm.remaining_secs {
            spec.push(("備份預估剩下".to_string(), minutes_text(r)));
        }
    }
    if let Some(h) = &disk.smart {
        spec.push(("累計讀取".to_string(), format::capacity(h.bytes_read)));
        spec.push(("通電時數".to_string(), format!("{} 小時", h.power_on_hours)));
        spec.push(("開機次數".to_string(), h.power_cycles.to_string()));
        spec.push(("不正常關機".to_string(), h.unsafe_shutdowns.to_string()));
    }
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    // 有 SMART 時統計數字多一排（健康度）
    let stat_rows: f32 = if disk.smart.is_some() { 2.0 } else { 1.0 };
    let bottom_h = (stat_rows * 66.0 - 14.0).max(spec_h);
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
    let mut items = vec![
        StatItem::new("使用中時間", format!("{:.0}%", disk.active)).glow(Some(with_alpha(theme::DISK, 0.5))),
        StatItem::new("平均回應時間", format!("{:.1} ms", disk.avg_response_ms)),
        StatItem::new("讀取速度", format::rate(disk.read_bps)).color(theme::DISK),
        StatItem::new("寫入速度", format::rate(disk.write_bps)).color(theme::DISK_WRITE),
    ];
    if let Some(h) = &disk.smart {
        let (status, color) = health_status(h);
        items.push(StatItem::new("SSD 健康", status).color(color));
        items.push(StatItem::new("已用壽命", format!("{}%", h.percent_used)).note("廠商估計"));
        items.push(StatItem::new("備用空間", format!("{}%", h.available_spare)).note(format!("低於 {}% 會警告", h.spare_threshold)));
        items.push(StatItem::new("累計寫入", format::capacity(h.bytes_written)));
    }
    let grid_h = stat_rows * 66.0 - 14.0;
    pagekit::stat_grid(c, a.left, bottom_top + (bottom_h - grid_h) / 2.0, spec_box.left - 32.0 - a.left, 4, 66.0, &items, 24.0);
}

/// 【行為】SMART 的整體判斷：有嚴重警告、媒體錯誤或備用空間低於門檻時「需要注意」（危險色），已用壽命 80% 以上「老化」（警告色），
///   其他「良好」。
pub fn health_status(h: &osview_model::SmartInfo) -> (&'static str, skia_safe::Color) {
    if h.critical_warning != 0 || h.media_errors > 0 || h.available_spare < h.spare_threshold {
        ("需要注意", theme::DANGER)
    } else if h.percent_used >= 80 {
        ("老化", theme::WARN)
    } else {
        ("良好", theme::DISK)
    }
}

// 歷史曲線的最大值（略過 NaN）；沒有曲線時是 0。
fn max_of(h: Option<&[f32]>) -> f64 {
    h.map_or(0.0, |h| h.iter().filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64)))
}
