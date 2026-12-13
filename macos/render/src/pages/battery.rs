//! 電池頁（只有筆電有）：電量曲線、電池功率曲線（充電實線綠、放電實線橘）、電量儀表、統計數字與規格表。
//! 資料來自 AppleSmartBattery（感測器執行緒每秒讀一次），溫度來自 SMC。

use osview_model::{keys, BatterySample, ChargeState, Snapshot};
use skia_safe::{Canvas, Color, Point, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit::{self, StatItem};
use crate::theme::{self, with_alpha, Face};

/// 低於這個電量時儀表與數字改用警告色。
const LOW_PERCENT: f32 = 20.0;

/// 【行為】充電狀態的顯示名稱：充電中、使用電池、未充電、已充飽。
pub fn state_name(s: ChargeState) -> &'static str {
    match s {
        ChargeState::Charging => "充電中",
        ChargeState::Discharging => "使用電池",
        ChargeState::NotCharging => "未充電",
        ChargeState::Full => "已充飽",
    }
}

/// 【行為】電量儀表與數字的顏色：充電中與已充飽用綠色，低電量用警告色（10% 以下危險色），其他用電池色。
pub fn level_color(b: &BatterySample) -> Color {
    match b.state {
        ChargeState::Charging | ChargeState::Full => theme::DISK,
        _ if b.percent < 10.0 => theme::DANGER,
        _ if b.percent < LOW_PERCENT => theme::WARN,
        _ => theme::BATTERY,
    }
}

/// 【行為】電池功率字樣：充電「充電 12.4 W」、放電「放電 8.1 W」、幾乎沒有電流時「0 W」。
pub fn power_text(b: &BatterySample) -> String {
    let w = b.power_w();
    if w > 0.05 {
        format!("充電 {}", format::watts(Some(w)))
    } else if w < -0.05 {
        format!("放電 {}", format::watts(Some(-w)))
    } else {
        "0 W".to_string()
    }
}

/// 【行為】剩餘時間的標籤與值：放電時「預估可用」、充電時「預估充飽」，其他狀態「剩餘時間 —」。
pub fn time_text(b: &BatterySample) -> (&'static str, String) {
    match b.state {
        ChargeState::Discharging => ("預估可用", b.minutes_to_empty.map_or("估算中".to_string(), |m| format::minutes(Some(m)))),
        ChargeState::Charging => ("預估充飽", b.minutes_to_full.map_or("估算中".to_string(), |m| format::minutes(Some(m)))),
        _ => ("剩餘時間", "—".to_string()),
    }
}

fn mah(v: Option<u32>) -> String {
    v.map_or("—".to_string(), |v| format!("{v} mAh"))
}

/// 【行為】畫電池整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, b: &BatterySample, frac: f32) {
    let subtitle = match &b.adapter_name {
        Some(n) => format!("{}　·　{n}", state_name(b.state)),
        None => state_name(b.state).to_string(),
    };
    let y = pagekit::header(c, a, "電池", &subtitle);
    let level = level_color(b);

    let cycles = match (b.cycle_count, b.design_cycles) {
        (Some(n), Some(d)) => format!("{n} / {d}"),
        (Some(n), None) => n.to_string(),
        _ => "—".to_string(),
    };
    let adapter = match (b.external, b.adapter_watts) {
        (true, Some(w)) => format!("{w:.0} W"),
        (true, None) => "已接上".to_string(),
        (false, _) => "未接上".to_string(),
    };
    let capacity = match (b.remaining_mah, b.full_mah) {
        (Some(r), Some(f)) => format!("{r} / {f} mAh"),
        _ => mah(b.remaining_mah.or(b.full_mah)),
    };
    let mut spec: Vec<(String, String)> = vec![
        ("剩餘／充飽".to_string(), capacity),
        ("設計容量".to_string(), mah(b.design_mah)),
        ("循環次數".to_string(), cycles),
        ("電壓／電流".to_string(), format!("{:.2} V　{} mA", b.voltage, b.amperage_ma.round() as i32)),
        ("電源轉接器".to_string(), adapter),
        ("轉接器輸入".to_string(), format::watts(b.adapter_input_w)),
        ("整機負載".to_string(), format::watts(b.system_load_w)),
        ("轉換損耗（估計）".to_string(), format::watts(b.adapter_loss_w)),
    ];
    for p in &b.ports {
        let who = if p.devices.is_empty() { String::new() } else { format!("，{}", p.devices.join("、")) };
        spec.push((format!("USB-C 埠 {} 輸出", p.index), format!("{}（{:.0} V{who}）", format::watts(Some(p.watts)), p.volts)));
    }
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let gauge_size = 150.0;
    let bottom_h = f32::max(gauge_size, spec_h);
    let charts_bottom = a.bottom - bottom_h - 22.0;
    let avail = charts_bottom - y - 22.0 - 18.0 - 22.0;
    let h1 = avail * 0.5;
    let h2 = avail - h1;

    // 電量
    let lx = a.left + gfx::label(c, &format!("電量（過去 {}）", format::window(s.window_seconds)), a.left, y, 12.0, theme::TEXT_DIM) + 18.0;
    pagekit::legend(c, lx, y, theme::BATTERY, "電量", 12.0);
    gfx::text(c, "100%", a.right, y, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let inner = pagekit::chart_card(c, Rect::new(a.left, y + 22.0, a.right, y + 22.0 + h1), theme::BATTERY, b.percent / 100.0 * 0.6, 4, 10, 10.0);
    gfx::series(c, inner, s.history(keys::BATTERY_PERCENT), 100.0, theme::BATTERY, frac, SeriesStyle::default());

    // 電池功率
    let py = y + 22.0 + h1 + 18.0;
    let charge = s.history(keys::BATTERY_CHARGE);
    let drain = s.history(keys::BATTERY_DRAIN);
    let peak = charge.iter().chain(drain.iter()).flat_map(|h| h.iter()).filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64));
    let wmax = format::nice_max(peak * 1.1, 10.0) as f32;
    let mut lx = a.left + gfx::label(c, "電池功率", a.left, py, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, py, theme::DISK, "充電", 12.0);
    pagekit::legend(c, lx, py, theme::POWER, "放電", 12.0);
    gfx::text(c, &format!("{wmax:.0} W"), a.right, py, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let w = b.power_w();
    let (glow_color, k) = if w >= 0.0 { (theme::DISK, w / wmax) } else { (theme::POWER, -w / wmax) };
    let inner = pagekit::chart_card(c, Rect::new(a.left, py + 22.0, a.right, py + 22.0 + h2), glow_color, k, 4, 10, 10.0);
    gfx::series(c, inner, charge, wmax, theme::DISK, frac, SeriesStyle::default());
    gfx::series(c, inner, drain, wmax, theme::POWER, frac, SeriesStyle::default());

    // 底部：電量儀表、統計、規格
    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let center = Point::new(a.left + gauge_size / 2.0, bottom_top + bottom_h / 2.0);
    gfx::ring(c, center, 62.0, 11.0, b.percent / 100.0, level, 135.0, 270.0, true);
    gfx::text(c, &format!("{:.0}%", b.percent), center.x, center.y - 22.0, 30.0, theme::TEXT, Face::MonoBold, TextAlign::Center);
    gfx::text(c, state_name(b.state), center.x, center.y + 16.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);

    let stats_left = a.left + gauge_size + 28.0;
    let (time_label, time_value) = time_text(b);
    let health_note = match (b.full_mah, b.design_mah) {
        (Some(f), Some(d)) => format!("{f} / {d} mAh"),
        _ => String::new(),
    };
    let stats = [
        StatItem::new("電量", format!("{:.0}%", b.percent)).color(level).glow(Some(with_alpha(level, 0.5))),
        StatItem::new("狀態", state_name(b.state)).color(level),
        StatItem::new("電池功率", power_text(b)),
        StatItem::new(time_label, time_value),
        StatItem::new("電池溫度", format::temp1(b.temp)),
        StatItem::new("健康度", b.health_percent().map_or("—".to_string(), |h| format!("{h:.0}%"))).note(health_note),
    ];
    pagekit::stat_grid(c, stats_left, bottom_top + (bottom_h - 148.0) / 2.0, spec_box.left - 28.0 - stats_left, 3, 78.0, &stats, 22.0);
}
