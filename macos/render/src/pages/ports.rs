//! 連接埠頁：每個實體埠（USB-C、MagSafe 等）一張卡片：連線狀態、正在用的傳輸、充電器協商或對外供電、插著的 USB 裝置；
//! 下面列出已連線的藍牙裝置與電量。埠來自 IORegistry（IOPort、IOUSBHostDevice），對外供電來自電池的 PowerOutDetails
//! （只有筆電有），每秒更新；藍牙來自 system_profiler，約每 15 秒更新（巧控配件的電量另外從 IORegistry 補）。
//! 藍牙下面是「麥克風與相機」：哪些 App 在用麥克風、在播聲音，相機有沒有在用（CoreAudio、CoreMediaIO，每秒更新）。

use osview_model::{AvUsage, BluetoothDevice, DisplayInfo, PortDisplay, PortInfo, Snapshot, UsbDevice};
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
    for d in &p.displays {
        lines.push((d.name.clone(), theme::TEXT_STRONG, true));
        lines.push((display_detail(d), theme::TEXT_DIM, false));
    }
    for d in &p.devices {
        lines.push((d.name.clone(), theme::TEXT_STRONG, true));
        lines.push((device_detail(d), theme::TEXT_DIM, false));
    }
    if p.connected && p.devices.is_empty() && p.displays.is_empty() && p.power_in.is_none() && !p.transports.is_empty() {
        lines.push(("（沒有認得的 USB 裝置）".to_string(), theme::TEXT_DIM, false));
    }
    lines
}

/// 「螢幕 · 8.1 Gbps（HBR3）× 4 通道」；速率或通道數讀不到時省略那一段。
fn display_detail(d: &PortDisplay) -> String {
    let mut s = "螢幕".to_string();
    if !d.link.is_empty() {
        s += &format!(" · {}", d.link.replace(" (", "（").replace(')', "）"));
    }
    if d.lanes > 0 {
        // 全形括號自己帶空白，後面直接接「×」才不會空太開
        s += &format!("{}× {} 通道", if d.link.is_empty() { " " } else { "" }, d.lanes);
    }
    s
}

fn device_detail(d: &UsbDevice) -> String {
    if d.vendor.is_empty() { speed_text(d.speed_bps) } else { format!("{} · {}", d.vendor, speed_text(d.speed_bps)) }
}

/// 【行為】畫連接埠整頁。
pub fn draw(c: &Canvas, a: Rect, s: &Snapshot) {
    let connected = s.ports.iter().filter(|p| p.connected).count();
    let y = pagekit::header(c, a, "連接埠與裝置", &format!("埠已連接 {connected}／{} 個　·　每秒更新", s.ports.len()));
    let mut row_top = y;
    if s.ports.is_empty() {
        gfx::text(c, "這台機器讀不到連接埠資訊", a.left, y, 14.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        row_top += 40.0;
    }

    let cols = s.ports.len().clamp(1, 3);
    let gap = 18.0;
    let card_w = (a.width() - gap * (cols as f32 - 1.0)) / cols as f32;
    let all_lines: Vec<Vec<(String, skia_safe::Color, bool)>> = s.ports.iter().map(|p| card_lines(s, p)).collect();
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

    // 下半部：左邊藍牙、右邊螢幕；兩邊各自畫到頁底，說明表找空位放（見下面）
    let list_top = row_top + 6.0;
    let mut bt_end = list_top;
    if let Some(devices) = &s.bluetooth {
        draw_bluetooth(c, Rect::new(a.left, list_top, a.left + a.width() * 0.5, a.bottom), devices);
        bt_end = list_top + 24.0 + devices.len().max(1) as f32 * BT_ROW_H;
    }
    // 藍牙下面接「麥克風與相機」
    if let Some(av) = &s.av {
        let top = if s.bluetooth.is_some() { bt_end + 10.0 } else { list_top };
        bt_end = draw_av(c, a.left, top, a.width() * 0.5, av);
    }
    let mut disp_end = list_top;
    if !s.displays.is_empty() {
        draw_displays(c, Rect::new(a.left + a.width() * 0.54, list_top, a.right, a.bottom), &s.displays);
        disp_end = list_top + 24.0 + s.displays.len() as f32 * DISPLAY_ROW_H - 10.0;
    }

    // 底部說明
    let spec: Vec<(String, String)> = vec![
        ("資料來源".to_string(), "IORegistry（IOPort、IOUSBHostDevice）".to_string()),
        ("藍牙、螢幕".to_string(), "system_profiler，約每 15 秒更新".to_string()),
        ("藍牙電量".to_string(), "system_profiler＋IORegistry".to_string()),
        ("麥克風、相機".to_string(), "CoreAudio、CoreMediaIO（只看狀態）".to_string()),
        ("充電器".to_string(), "USB-PD 協商的上限，不是實際用量".to_string()),
        ("對外供電".to_string(), if s.battery.is_some() { "電池的 PowerOutDetails".to_string() } else { "這台讀不到".to_string() }),
    ];
    // 說明表是這頁最不要緊的：右下角放得下就放右下，否則放左邊藍牙清單下面，兩邊都會蓋到清單就不畫
    let spec_h = 28.0 + spec.len() as f32 * 21.0 - 4.0;
    let spec_top = a.bottom - spec_h;
    if disp_end + 8.0 <= spec_top {
        gfx::spec_table(c, a.right, spec_top, &spec);
    } else if bt_end + 8.0 <= spec_top {
        gfx::spec_table(c, a.left + a.width() * 0.5, spec_top, &spec);
    }
}

/// 藍牙清單每個裝置佔的高度。
const BT_ROW_H: f32 = 50.0;
/// 螢幕清單每台螢幕佔的高度。
const DISPLAY_ROW_H: f32 = 70.0;

/// 在 left、top 畫「麥克風與相機」：每台相機一列（使用中用警告色），再一列麥克風、一列播放聲音；回傳畫到的最底下 y。
fn draw_av(c: &Canvas, left: f32, top: f32, width: f32, av: &AvUsage) -> f32 {
    gfx::label(c, "麥克風與相機", left, top, 12.0, theme::TEXT_DIM);
    let row = |c: &Canvas, y: f32, label: &str, value: &str, color: skia_safe::Color| {
        gfx::text(c, label, left, y, 13.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);
        let face = gfx::face_for(value, false);
        gfx::text(c, &ellipsize(value, 13.0, face, width - 76.0), left + 76.0, y, 13.0, color, face, TextAlign::Left);
    };
    let mut y = top + 24.0;
    for (name, running) in &av.cameras {
        let state = if *running { "使用中" } else { "沒在用" };
        row(c, y, "相機", &format!("{name}　{state}"), if *running { theme::WARN } else { theme::TEXT_DIM });
        y += AV_ROW_H;
    }
    let list = |apps: &[String], none: &str| if apps.is_empty() { none.to_string() } else { apps.join("、") };
    let mic_color = if av.mic_apps.is_empty() { theme::TEXT_DIM } else { theme::WARN };
    row(c, y, "麥克風", &list(&av.mic_apps, "沒有程式在用"), mic_color);
    y += AV_ROW_H;
    let play_color = if av.playing_apps.is_empty() { theme::TEXT_DIM } else { theme::TEXT };
    row(c, y, "播放聲音", &list(&av.playing_apps, "沒有程式在播"), play_color);
    y + AV_ROW_H - 6.0
}

/// 「麥克風與相機」每列的高度。
const AV_ROW_H: f32 = 22.0;

/// 【行為】藍牙電量的顏色：20% 以下警告色、10% 以下危險色，其他用藍牙區塊的藍色。
fn battery_color(percent: f32) -> skia_safe::Color {
    if percent < 10.0 { theme::DANGER } else if percent < 20.0 { theme::WARN } else { theme::P_CORE }
}

/// 在 r 裡畫「藍牙裝置（已連線）」清單：每個裝置一列名稱與種類，下面一排各部位電量的小橫條。
fn draw_bluetooth(c: &Canvas, r: Rect, devices: &[BluetoothDevice]) {
    gfx::label(c, "藍牙裝置（已連線）", r.left, r.top, 12.0, theme::TEXT_DIM);
    if devices.is_empty() {
        gfx::text(c, "目前沒有連線中的藍牙裝置", r.left, r.top + 24.0, 13.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        return;
    }
    let row_h = BT_ROW_H;
    for (i, d) in devices.iter().enumerate() {
        let y = r.top + 24.0 + i as f32 * row_h;
        if y + row_h > r.bottom {
            break;
        }
        let nw = gfx::text(c, &ellipsize(&d.name, 14.0, Face::UiBold, r.width() * 0.6), r.left, y, 14.0, theme::TEXT_STRONG, Face::UiBold, TextAlign::Left);
        gfx::text(c, &d.kind, r.left + nw + 10.0, y + 2.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        if d.batteries.is_empty() {
            gfx::text(c, "沒有回報電量", r.left, y + 22.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
            continue;
        }
        // 各部位一格：「左耳」標籤、小橫條、百分比
        let cell_w = (r.width() / d.batteries.len().max(3) as f32).min(200.0);
        for (k, b) in d.batteries.iter().enumerate() {
            let x = r.left + k as f32 * cell_w;
            let lw = gfx::text(c, &b.part, x, y + 22.0, 12.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);
            let pct = format!("{:.0}%", b.percent);
            let track = Rect::new(x + lw + 8.0, y + 27.0, x + cell_w - 52.0, y + 33.0);
            if track.width() > 8.0 {
                gfx::fill_round(c, track, 3.0, with_alpha(theme::WHITE, 0.06));
                let k = (b.percent / 100.0).clamp(0.0, 1.0);
                gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * k).max(3.0), track.bottom), 3.0, battery_color(b.percent));
            }
            gfx::text(c, &pct, x + cell_w - 16.0, y + 22.0, 12.0, battery_color(b.percent), Face::Mono, TextAlign::Right);
        }
    }
}

/// 在 r 裡畫「螢幕」清單：名稱與種類、解析度與更新率、亮度滑桿。
fn draw_displays(c: &Canvas, r: Rect, displays: &[DisplayInfo]) {
    gfx::label(c, "螢幕", r.left, r.top, 12.0, theme::TEXT_DIM);
    let row_h = DISPLAY_ROW_H;
    for (i, d) in displays.iter().enumerate() {
        let y = r.top + 24.0 + i as f32 * row_h;
        if y + row_h > r.bottom + 20.0 {
            break;
        }
        let title = if d.main && displays.len() > 1 { format!("{}（主螢幕）", d.name) } else { d.name.clone() };
        let nw = gfx::text(c, &ellipsize(&title, 14.0, Face::UiBold, r.width() * 0.6), r.left, y, 14.0, theme::TEXT_STRONG, Face::UiBold, TextAlign::Left);
        gfx::text(c, &d.kind, r.left + nw + 10.0, y + 2.0, 12.0, theme::TEXT_DIM, Face::Ui, TextAlign::Left);
        let res = match (d.resolution, d.refresh_hz) {
            (Some((w, h)), Some(hz)) => format!("{w} × {h} @ {hz:.0} Hz"),
            (Some((w, h)), None) => format!("{w} × {h}"),
            _ => "—".to_string(),
        };
        let px = d.pixels.filter(|p| Some(*p) != d.resolution).map_or(String::new(), |(w, h)| format!("（實際 {w} × {h}）"));
        gfx::text(c, &format!("{res}{px}"), r.left, y + 22.0, 12.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);
        if let Some(b) = d.brightness {
            let lw = gfx::text(c, "亮度", r.left, y + 42.0, 12.0, theme::TEXT_SOFT, Face::Ui, TextAlign::Left);
            let v = format!("{b:.0}%");
            let vw = gfx::measure(&v, 12.0, Face::Ui);
            let track = Rect::new(r.left + lw + 8.0, y + 47.0, r.right - vw - 12.0, y + 53.0);
            if track.width() > 8.0 {
                gfx::fill_round(c, track, 3.0, with_alpha(theme::WHITE, 0.06));
                gfx::fill_round(c, Rect::new(track.left, track.top, track.left + (track.width() * b / 100.0).max(3.0), track.bottom), 3.0, theme::BATTERY);
            }
            gfx::text(c, &v, r.right, y + 42.0, 12.0, theme::TEXT, Face::Ui, TextAlign::Right);
        }
    }
}
