//! 網路頁：某一張網路介面卡的輸送量曲線（接收實線填色、傳送虛線）、傳送與接收大數字、規格表。
//! 從 Windows Rust 版移植；規格表加上連線速度與 MAC 位址。Wi-Fi 介面另外列出訊號、雜訊、頻道、標準與安全性。

use osview_model::{keys, NicKind, NicSample, Snapshot};
use skia_safe::{Canvas, Paint, Rect};

use crate::format;
use crate::gfx::{self, SeriesStyle, TextAlign};
use crate::pagekit;
use crate::theme::{self, with_alpha, Face};

/// 【行為】畫 nic 這張網卡的整頁；frac 給曲線平滑捲動用。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot, nic: &NicSample, frac: f32) {
    let y = pagekit::header(c, a, kind_name(nic), &format!("{}（{}）", display_name(&nic.name), nic.key));

    // Wi-Fi 的連線速度用 CoreWLAN 協商的速率（介面回報的 link speed 常是固定值）
    let speed = match nic.wifi.as_ref().and_then(|w| w.tx_rate_mbps) {
        Some(m) => format!("{m:.0} Mbps"),
        None if nic.link_speed > 0 => format::bits(nic.link_speed as f64 / 8.0),
        None => "—".to_string(),
    };
    let mut spec: Vec<(String, String)> = vec![
        ("介面名稱".to_string(), nic.key.clone()),
        ("連線類型".to_string(), kind_name(nic).to_string()),
        ("連線速度".to_string(), speed),
        ("MAC 位址".to_string(), if nic.mac.is_empty() { "—".to_string() } else { nic.mac.clone() }),
        ("IPv4 位址".to_string(), nic.ipv4.clone().unwrap_or_else(|| "—".to_string())),
        ("IPv6 位址".to_string(), nic.ipv6.clone().unwrap_or_else(|| "—".to_string())),
        ("錯誤封包".to_string(), errors_text(nic)),
    ];
    if let Some(w) = &nic.wifi {
        let noise = match (w.noise_dbm, w.snr_db()) {
            (Some(n), Some(snr)) => format!("{n} dBm　訊噪比 {snr} dB"),
            _ => "—".to_string(),
        };
        let width = w.width_mhz.map_or(String::new(), |m| format!(" · {m} MHz"));
        spec.push(("雜訊".to_string(), noise));
        spec.push(("頻道".to_string(), format!("{}（{}{width}）", w.channel, w.band)));
        spec.push(("標準".to_string(), w.standard.clone()));
        spec.push(("安全性".to_string(), w.security.clone()));
    }
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let bottom_h = 70f32.max(spec_h);

    let recv = s.history(&keys::nic_recv(&nic.key));
    let send = s.history(&keys::nic_send(&nic.key));
    let peak_bits = max_of(recv).max(max_of(send)) * 8.0;
    let scale_bits = format::nice_max(peak_bits, 100_000.0);
    let scale_bytes = (scale_bits / 8.0) as f32;

    let mut lx = a.left + gfx::label(c, &format!("輸送量（過去 {}）", format::window(s.window_seconds)), a.left, y, 12.0, theme::TEXT_DIM) + 18.0;
    lx = pagekit::legend(c, lx, y, theme::NETWORK, "接收", 12.0);
    pagekit::legend(c, lx, y, theme::NETWORK_SEND, "傳送（虛線）", 12.0);
    gfx::text(c, &format::bits(scale_bytes as f64), a.right, y, 12.0, theme::TEXT_DIM, Face::Mono, TextAlign::Right);
    let card = Rect::new(a.left, y + 22.0, a.right, a.bottom - bottom_h - 24.0);
    let intensity = (nic.recv_bps.max(nic.send_bps) / scale_bytes as f64).min(1.0) as f32 * 0.7;
    let inner = pagekit::chart_card(c, card, theme::NETWORK, intensity, 4, 10, 10.0);
    gfx::series(c, inner, recv, scale_bytes, theme::NETWORK, frac, SeriesStyle::default());
    gfx::series(c, inner, send, scale_bytes, theme::NETWORK_SEND, frac, SeriesStyle { fill: false, dashed: true, ..SeriesStyle::default() });

    let bottom_top = a.bottom - bottom_h;
    let spec_box = gfx::spec_table(c, a.right, bottom_top + (bottom_h - spec_h) / 2.0, &spec);
    let sy = bottom_top + (bottom_h - 62.0) / 2.0;
    // 大數字平均排在規格表左邊；Wi-Fi 多一個訊號強度，字縮小一點才放得下
    let mut stats = vec![
        ("傳送".to_string(), format::bits(nic.send_bps), theme::NETWORK_SEND),
        ("接收".to_string(), format::bits(nic.recv_bps), theme::NETWORK),
    ];
    if let Some(w) = &nic.wifi {
        stats.push((format!("訊號（{}）", w.quality()), format!("{} dBm", w.rssi_dbm), signal_color(w.rssi_dbm)));
    }
    let slot = ((spec_box.left - 24.0 - a.left) / stats.len() as f32).min(260.0);
    let size = if stats.len() > 2 { 28.0 } else { 34.0 };
    for (i, (label, value, color)) in stats.iter().enumerate() {
        big_stat(c, a.left + i as f32 * slot, sy, label, value, *color, size);
    }
}

/// 【行為】Wi-Fi 訊號強度的顏色：-60 dBm 以上綠、-70 以上警告色，再低危險色。
pub fn signal_color(rssi: i32) -> skia_safe::Color {
    if rssi >= -60 { theme::DISK } else if rssi >= -70 { theme::WARN } else { theme::DANGER }
}

// 左側一條色條加「標籤＋發光大數字」。
fn big_stat(c: &Canvas, x: f32, y: f32, label: &str, value: &str, color: skia_safe::Color, size: f32) {
    let mut p = Paint::default();
    p.set_color(color);
    p.set_anti_alias(true);
    c.draw_round_rect(Rect::new(x, y, x + 3.0, y + 62.0), 1.5, 1.5, &p);
    gfx::label(c, label, x + 14.0, y, 12.0, theme::TEXT_DIM);
    gfx::glow_text(c, value, x + 14.0, y + 20.0 + (34.0 - size) / 2.0, size, theme::TEXT, with_alpha(color, 0.45), Face::MonoBold, TextAlign::Left);
}

/// 【行為】介面的顯示名稱：系統給英文名稱時（命令列執行的程式拿不到中文翻譯）換成台灣用語，其他原樣回傳。
pub fn display_name(name: &str) -> String {
    match name {
        "Ethernet" => "乙太網路".to_string(),
        "Thunderbolt Bridge" => "Thunderbolt 橋接器".to_string(),
        other => other.to_string(),
    }
}

/// 【行為】錯誤封包一行：「收 0・送 0・丟棄 0・碰撞 0」（介面啟用以來的累計）；最近 60 秒有變多時後面加「（剛增加）」。
pub fn errors_text(nic: &NicSample) -> String {
    let e = &nic.errors;
    let base = format!("收 {}・送 {}・丟棄 {}・碰撞 {}", e.in_errors, e.out_errors, e.in_drops, e.collisions);
    if nic.errors_recent { format!("{base}（剛增加）") } else { base }
}

/// 【行為】網卡種類的顯示名稱：乙太網路、Wi-Fi、iPhone 熱點（名稱是 iPad 開頭時 iPad 熱點），其他種類顯示「網路」。
pub fn kind_name(nic: &NicSample) -> &'static str {
    match nic.kind {
        NicKind::Ethernet => "乙太網路",
        NicKind::WiFi => "Wi-Fi",
        NicKind::Hotspot if nic.name.starts_with("iPad") => "iPad 熱點",
        NicKind::Hotspot => "iPhone 熱點",
        NicKind::Other => "網路",
    }
}

// 歷史曲線的最大值（略過 NaN）；沒有曲線時是 0。
fn max_of(h: Option<&[f32]>) -> f64 {
    h.map_or(0.0, |h| h.iter().filter(|v| !v.is_nan()).fold(0.0f64, |m, &v| m.max(v as f64)))
}
