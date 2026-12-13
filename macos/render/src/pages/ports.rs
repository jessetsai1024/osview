//! 連接埠頁：每個實體埠（USB-C、MagSafe 等）一張卡片：連線狀態、正在用的傳輸、充電器協商或對外供電、插著的 USB 裝置。
//! 資料來自 IORegistry（IOPort、IOUSBHostDevice），對外供電來自電池的 PowerOutDetails（只有筆電有），每秒更新。

use osview_model::{PortInfo, Snapshot, UsbDevice};
use skia_safe::{Canvas, Rect};

use crate::format;
use crate::gfx::{self, TextAlign};
use crate::pagekit::{self, ellipsize};
use crate::theme::{self, with_alpha, Face};

/// 這頁的代表色。
pub const COLOR: skia_safe::Color = theme::NETWORK_SEND;
const LINE_H: f32 = 20.0;

/// 【行為】傳輸代號的中文名稱：USB2→USB 2、USB3→USB 3、CIO→Thunderbolt／USB4，其他照原名。
pub fn transport_name(t: &str) -> String {
    match t {
        "USB2" => "USB 2".to_string(),
        "USB3" => "USB 3".to_string(),
        "CIO" => "Thunderbolt／USB4".to_string(),
        other => other.to_string(),
    }
}

/// 【行為】USB 連線速度字樣：「480 Mbps（USB 2）」「10 Gbps（USB 3）」；0 寫「—」。
pub fn speed_text(bps: u64) -> String {
    let generation = match bps {
        0 => return "—".to_string(),
        b if b <= 12_000_000 => "USB 1",
        b if b <= 480_000_000 => "USB 2",
        b if b <= 20_000_000_000 => "USB 3",
        _ => "USB4",
    };
    let v = if bps >= 1_000_000_000 { format!("{} Gbps", bps / 1_000_000_000) } else { format!("{} Mbps", bps as f64 / 1e6) };
    format!("{v}（{generation}）")
}

/// 【行為】埠的顯示名稱：「USB-C 2」「MagSafe 3」（MagSafe 只有一個，不加編號）。
pub fn port_title(p: &PortInfo) -> String {
    if p.kind.starts_with("MagSafe") { p.kind.clone() } else { format!("{} {}", p.kind, p.number) }
}

/// 一張卡片的內容行：（文字, 顏色, 是否粗體）。
fn card_lines(s: &Snapshot, p: &PortInfo) -> Vec<(String, skia_safe::Color, bool)> {
    let mut lines = Vec::new();
    let transports = if p.transports.is_empty() {
        if p.connected { "只有供電".to_string() } else { "—".to_string() }
    } else {
        p.transports.iter().map(|t| transport_name(t)).collect::<Vec<_>>().join("、")
    };
    lines.push((format!("傳輸：{transports}"), theme::TEXT_SOFT, false));
    if let Some(c) = p.power_in {
        lines.push((format!("充電器 {}（{:.0} V · {:.2} A）", format::watts(Some(c.watts)), c.volts, c.amps), theme::DISK, false));
        if let Some(w) = s.battery.as_ref().and_then(|b| b.adapter_input_w) {
            lines.push((format!("實際輸入 {}", format::watts(Some(w))), theme::TEXT_SOFT, false));
        }
    }
    // USB-C 的編號就是電池 PowerOutDetails 的 PortIndex
    if let Some(out) = s.battery.as_ref().and_then(|b| b.ports.iter().find(|o| p.kind == "USB-C" && o.index == p.number)) {
        lines.push((format!("對外供電 {}（{:.0} V · {:.2} A）", format::watts(Some(out.watts)), out.volts, out.amps), theme::POWER, false));
    }
    for d in &p.devices {
        lines.push((d.name.clone(), theme::TEXT_STRONG, true));
        lines.push((device_detail(d), theme::TEXT_DIM, false));
    }
    if p.connected && p.devices.is_empty() && p.power_in.is_none() && !p.transports.is_empty() {
        lines.push(("（沒有認得的 USB 裝置）".to_string(), theme::TEXT_DIM, false));
    }
    lines
}

fn device_detail(d: &UsbDevice) -> String {
    if d.vendor.is_empty() { speed_text(d.speed_bps) } else { format!("{} · {}", d.vendor, speed_text(d.speed_bps)) }
}

/// 【行為】畫連接埠整頁。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot) {
    let connected = s.ports.iter().filter(|p| p.connected).count();
    let y = pagekit::header(c, a, "連接埠", &format!("已連接 {connected}／{} 個　·　每秒更新", s.ports.len()));
    if s.ports.is_empty() {
        gfx::text(c, "這台機器讀不到連接埠資訊", a.left, y, 14.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        return;
    }

    let cols = s.ports.len().clamp(1, 3);
    let gap = 18.0;
    let card_w = (a.width() - gap * (cols as f32 - 1.0)) / cols as f32;
    let all_lines: Vec<Vec<(String, skia_safe::Color, bool)>> = s.ports.iter().map(|p| card_lines(s, p)).collect();
    let mut row_top = y;
    for (row, chunk) in s.ports.chunks(cols).enumerate() {
        let lines_in_row = all_lines[row * cols..row * cols + chunk.len()].iter().map(Vec::len).max().unwrap_or(0);
        let card_h = 58.0 + lines_in_row as f32 * LINE_H + 14.0;
        for (i, p) in chunk.iter().enumerate() {
            let r = Rect::new(a.left + i as f32 * (card_w + gap), row_top, a.left + i as f32 * (card_w + gap) + card_w, row_top + card_h);
            let accent = if p.connected { COLOR } else { with_alpha(theme::WHITE, 0.25) };
            gfx::card(c, r, 12.0, with_alpha(accent, if p.connected { 0.45 } else { 0.12 }), if p.connected { 14.0 } else { 0.0 }, with_alpha(accent, 0.18));
            let pad = 16.0;
            gfx::text(c, &port_title(p), r.left + pad, r.top + 14.0, 18.0, theme::TEXT_STRONG, Face::Ui, TextAlign::Left);
            let status = if p.connected { "已連接" } else { "未連接" };
            gfx::text(c, status, r.right - pad, r.top + 17.0, 12.0, if p.connected { COLOR } else { theme::TEXT_DIM }, Face::Ui, TextAlign::Right);
            let supported = p.supported.iter().map(|t| transport_name(t)).collect::<Vec<_>>().join("／");
            let sup = if supported.is_empty() { "只供電".to_string() } else { format!("支援 {supported}") };
            gfx::text(c, &ellipsize(&sup, 11.0, Face::Ui, card_w - pad * 2.0), r.left + pad, r.top + 38.0, 11.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
            for (k, (text, color, bold)) in all_lines[row * cols + i].iter().enumerate() {
                let face = if *bold { Face::UiBold } else { Face::Ui };
                gfx::text(c, &ellipsize(text, 13.0, face, card_w - pad * 2.0), r.left + pad, r.top + 58.0 + k as f32 * LINE_H, 13.0, *color, face, TextAlign::Left);
            }
        }
        row_top += card_h + gap;
    }

    // 底部說明
    let spec: Vec<(String, String)> = vec![
        ("資料來源".to_string(), "IORegistry（IOPort、IOUSBHostDevice）".to_string()),
        ("充電器".to_string(), "USB-PD 協商的上限，不是實際用量".to_string()),
        ("對外供電".to_string(), if s.battery.is_some() { "電池的 PowerOutDetails".to_string() } else { "這台讀不到".to_string() }),
    ];
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    gfx::spec_table(c, a.right, a.bottom - spec_h, &spec);
}
