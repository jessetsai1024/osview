//! Wi-Fi 連線狀態：CoreWLAN 的 CWWiFiClient（不需權限，約 0.2 毫秒）。訊號、雜訊、速率、頻道、標準、安全性都讀得到；
//! 網路名稱（SSID）與 BSSID 要「定位」權限，讀不到所以不顯示。感測器執行緒每秒讀一次。

use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::NSString;

use osview_model::WifiInfo;

// 讓連結器帶上 CoreWLAN；類別用 AnyClass::get 找，找不到就回 None，不會 panic
#[link(name = "CoreWLAN", kind = "framework")]
unsafe extern "C" {}

/// 【行為】讀目前 Wi-Fi 介面的連線狀態；沒有 Wi-Fi、沒開或沒連上任何網路時 None。
pub(crate) fn read_wifi() -> Option<WifiInfo> {
    autoreleasepool(|_| unsafe {
        let cls = AnyClass::get("CWWiFiClient")?;
        let client: *mut AnyObject = msg_send![cls, sharedWiFiClient];
        if client.is_null() {
            return None;
        }
        let iface: *mut AnyObject = msg_send![client, interface];
        if iface.is_null() {
            return None;
        }
        let channel: *mut AnyObject = msg_send![iface, wlanChannel];
        let rssi: isize = msg_send![iface, rssiValue];
        // 沒連上時 rssi 是 0、頻道是 nil
        if channel.is_null() || rssi == 0 {
            return None;
        }
        let name: *mut NSString = msg_send![iface, interfaceName];
        let noise: isize = msg_send![iface, noiseMeasurement];
        let rate: f64 = msg_send![iface, transmitRate];
        let phy: isize = msg_send![iface, activePHYMode];
        let security: isize = msg_send![iface, security];
        let tx_power: isize = msg_send![iface, transmitPower];
        let number: isize = msg_send![channel, channelNumber];
        let band: isize = msg_send![channel, channelBand];
        let width: isize = msg_send![channel, channelWidth];
        Some(WifiInfo {
            interface: if name.is_null() { String::new() } else { (*name).to_string() },
            rssi_dbm: rssi as i32,
            noise_dbm: (noise != 0).then_some(noise as i32),
            tx_rate_mbps: (rate > 0.0).then_some(rate as f32),
            channel: number.max(0) as u32,
            band: band_name(band).to_string(),
            width_mhz: width_mhz(width),
            standard: phy_name(phy).to_string(),
            security: security_name(security).to_string(),
            tx_power_mw: (tx_power > 0).then_some(tx_power as u32),
        })
    })
}

/// CWChannelBand：1 = 2.4 GHz、2 = 5 GHz、3 = 6 GHz。
fn band_name(b: isize) -> &'static str {
    match b { 1 => "2.4 GHz", 2 => "5 GHz", 3 => "6 GHz", _ => "—" }
}

/// CWChannelWidth：1 = 20、2 = 40、3 = 80、4 = 160 MHz。
fn width_mhz(w: isize) -> Option<u32> {
    match w { 1 => Some(20), 2 => Some(40), 3 => Some(80), 4 => Some(160), _ => None }
}

/// CWPHYMode：1 = 11a、2 = 11b、3 = 11g、4 = 11n（Wi-Fi 4）、5 = 11ac（Wi-Fi 5）、6 = 11ax（Wi-Fi 6／6E）、7 = 11be（Wi-Fi 7）。
fn phy_name(p: isize) -> &'static str {
    match p {
        1 => "802.11a",
        2 => "802.11b",
        3 => "802.11g",
        4 => "Wi-Fi 4（802.11n）",
        5 => "Wi-Fi 5（802.11ac）",
        6 => "Wi-Fi 6（802.11ax）",
        7 => "Wi-Fi 7（802.11be）",
        _ => "—",
    }
}

/// CWSecurity 的中文名稱（只列常見的）。
fn security_name(s: isize) -> &'static str {
    match s {
        0 => "沒有加密",
        1 => "WEP",
        2 | 3 => "WPA 個人",
        4 => "WPA2 個人",
        5 => "WPA／WPA2 個人",
        7..=10 => "企業級（WPA／WPA2）",
        11 => "WPA3 個人",
        12 => "WPA3 企業級",
        13 => "WPA2／WPA3 個人",
        _ => "—",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_names() {
        assert_eq!((band_name(2), width_mhz(3), phy_name(6), security_name(4)), ("5 GHz", Some(80), "Wi-Fi 6（802.11ax）", "WPA2 個人"));
    }

    /// 連著 Wi-Fi 時：數字在合理範圍；沒連時 None 也算通過。
    #[test]
    fn reads_wifi_if_connected() {
        let Some(w) = read_wifi() else { return };
        eprintln!("{w:?}");
        assert!((-110..0).contains(&w.rssi_dbm) && w.channel > 0);
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 MacBook Air M5 用 Wi-Fi 連 iPhone 熱點實測：rssi -30、noise -96、transmitRate 960、channel 149、
//   band 2（5 GHz）、width 3（80 MHz）、activePHYMode 6（11ax）、security 4（WPA2 個人）、transmitPower 19；
//   ssid／bssid 是 nil（要定位權限）。沒連線時 rssi 0、wlanChannel nil。system_profiler SPAirPortDataType 要 5 秒，別用。
// #endregion
