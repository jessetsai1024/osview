//! 已連線的藍牙裝置與電量：跑 `system_profiler SPBluetoothDataType -json`（不需權限，約 0.05～0.1 秒）。
//! AirPods 的左右耳與充電盒電量只有這裡讀得到（IORegistry 沒有）；巧控板、巧控鍵盤的電量反過來只在 IORegistry，
//! 用藍牙位址對上。感測器執行緒每 BLUETOOTH_INTERVAL 讀一次。

use std::process::Command;
use std::time::Duration;

use core_foundation::string::CFString;
use osview_model::{BluetoothBattery, BluetoothDevice};
use serde_json::Value;

use crate::ffi::{cf_i64, cf_string, services};

/// 兩次讀取的間隔：子行程不便宜，藍牙裝置與電量也不會一秒一變。
pub(crate) const BLUETOOTH_INTERVAL: Duration = Duration::from_secs(15);

/// 【行為】列出目前已連線的藍牙裝置與它們回報的電量；跑不了 system_profiler 或格式不對時 None，沒有已連線裝置時是空的。
///   system_profiler 沒給電量的裝置，會用藍牙位址到 IORegistry 找 BatteryPercent 補上（巧控板、巧控鍵盤是這樣）。
pub(crate) fn read_bluetooth() -> Option<Vec<BluetoothDevice>> {
    let out = Command::new("/usr/sbin/system_profiler").args(["SPBluetoothDataType", "-json"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&serde_json::from_slice(&out.stdout).ok()?, &ioreg_batteries())
}

/// IORegistry 裡有 BatteryPercent 的藍牙 HID 裝置：（正規化後的位址, 電量 %）。
fn ioreg_batteries() -> Vec<(String, f32)> {
    let (addr_key, pct_key) = (CFString::new("DeviceAddress"), CFString::new("BatteryPercent"));
    services("AppleDeviceManagementHIDEventService")
        .iter()
        .filter_map(|s| {
            let addr = cf_string(s.property(&addr_key).get())?;
            let pct = cf_i64(s.property(&pct_key).get())?;
            Some((normalize_address(&addr), (pct as f32).clamp(0.0, 100.0)))
        })
        .collect()
}

/// 藍牙位址只留十六進位數字、轉小寫：system_profiler 給「AA:BB:…」，IORegistry 給「aa-bb-…」之類，這樣才對得上。
fn normalize_address(a: &str) -> String {
    a.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect()
}

/// 從 system_profiler 的 JSON 取出已連線的裝置（device_connected 陣列，每個元素是 {名稱: 屬性}）；
/// JSON 裡沒有電量的裝置，用 device_address 到 ioreg（ioreg_batteries 的結果）找。
fn parse(v: &Value, ioreg: &[(String, f32)]) -> Option<Vec<BluetoothDevice>> {
    let root = v.get("SPBluetoothDataType")?.get(0)?;
    let mut list = Vec::new();
    for entry in root.get("device_connected").and_then(Value::as_array).into_iter().flatten() {
        let Some(obj) = entry.as_object() else { continue };
        for (name, info) in obj {
            let mut batteries: Vec<BluetoothBattery> = info
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| {
                    let part = k.strip_prefix("device_batteryLevel")?;
                    let percent = v.as_str()?.trim().trim_end_matches('%').trim().parse::<f32>().ok()?;
                    Some(BluetoothBattery { part: part_name(part), percent: percent.clamp(0.0, 100.0) })
                })
                .collect();
            if batteries.is_empty() {
                let addr = info.get("device_address").and_then(Value::as_str).map(normalize_address).unwrap_or_default();
                if let Some((_, pct)) = ioreg.iter().find(|(a, _)| !addr.is_empty() && *a == addr) {
                    batteries.push(BluetoothBattery { part: part_name(""), percent: *pct });
                }
            }
            batteries.sort_by_key(|b| part_order(&b.part));
            let kind = info.get("device_minorType").and_then(Value::as_str).unwrap_or_default();
            list.push(BluetoothDevice { name: name.clone(), kind: kind_name(kind), batteries });
        }
    }
    Some(list)
}

/// device_batteryLevel 後面的部位名稱換成中文：Left 左耳、Right 右耳、Case 充電盒、Main 電量；其他照原樣。
fn part_name(part: &str) -> String {
    match part {
        "Left" => "左耳",
        "Right" => "右耳",
        "Case" => "充電盒",
        "Main" | "" => "電量",
        other => other,
    }
    .to_string()
}

fn part_order(part: &str) -> u8 {
    match part { "電量" => 0, "左耳" => 1, "右耳" => 2, "充電盒" => 3, _ => 4 }
}

/// device_minorType 換成中文：耳機、滑鼠、鍵盤、觸控板；前面帶「Magic 」的（巧控板回報「Magic Trackpad」）也一樣。
/// 其他照原樣（空的寫「藍牙裝置」）。
fn kind_name(kind: &str) -> String {
    match kind.strip_prefix("Magic ").unwrap_or(kind) {
        "Headphones" | "Headset" => "耳機",
        "Mouse" => "滑鼠",
        "Keyboard" => "鍵盤",
        "Trackpad" => "觸控板",
        "" => "藍牙裝置",
        _ => kind,
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_airpods_and_ignores_disconnected() {
        let json = r#"{"SPBluetoothDataType":[{"controller_properties":{},
            "device_connected":[{"AirPods Pro":{"device_batteryLevelCase":"89%","device_batteryLevelLeft":"100%",
                "device_batteryLevelRight":"98 %","device_minorType":"Headphones"}},
                {"Magic Mouse":{"device_batteryLevelMain":"45%","device_minorType":"Mouse"}}],
            "device_not_connected":[{"iPad":{}}]}]}"#;
        let list = parse(&serde_json::from_str(json).unwrap(), &[]).unwrap();
        assert_eq!(list.len(), 2);
        let parts: Vec<(&str, f32)> = list[0].batteries.iter().map(|b| (b.part.as_str(), b.percent)).collect();
        assert_eq!(parts, vec![("左耳", 100.0), ("右耳", 98.0), ("充電盒", 89.0)]);
        assert_eq!(list[0].kind, "耳機");
        assert_eq!((list[1].kind.as_str(), list[1].batteries[0].part.as_str()), ("滑鼠", "電量"));
    }

    #[test]
    fn fills_missing_battery_from_ioreg_by_address() {
        let json = r#"{"SPBluetoothDataType":[{"device_connected":[
            {"Trackpad":{"device_address":"00:11:AA:BB:CC:DD","device_minorType":"Magic Trackpad"}},
            {"Other":{"device_address":"00:11:22:33:44:55"}},
            {"Mouse":{"device_address":"00:11:AA:BB:CC:DD","device_batteryLevelMain":"45%"}}]}]}"#;
        let ioreg = [("0011aabbccdd".to_string(), 81.0)];
        let list = parse(&serde_json::from_str(json).unwrap(), &ioreg).unwrap();
        assert_eq!((list[0].batteries[0].part.as_str(), list[0].batteries[0].percent), ("電量", 81.0));
        assert_eq!(list[0].kind, "觸控板");
        assert!(list[1].batteries.is_empty());
        // system_profiler 已經有電量時不覆蓋
        assert_eq!(list[2].batteries[0].percent, 45.0);
        assert_eq!(normalize_address("aa-BB-0c"), "aabb0c");
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 MacBook Air M5 接 AirPods Pro 2 實測：IORegistry 沒有任何 BatteryPercent；system_profiler 的 JSON 有
//   device_batteryLevelLeft／Right／Case（字串「89%」）、device_minorType「Headphones」，一次 0.05～0.11 秒。
//   巧控滑鼠、鍵盤的欄位名稱沒看過（猜是 device_batteryLevelMain），所以 device_batteryLevel 開頭的全部收。
//   沒連線的裝置（device_not_connected）會留著上次的電量，不能拿來顯示。
// 2026-12-14 M4 Mac mini 接巧控板（0x0265）、巧控鍵盤（0x029A）實測：system_profiler 完全沒有電量欄位，
//   電量在 IORegistry 的 AppleDeviceManagementHIDEventService（BatteryPercent 81／85，DeviceAddress 17 字元）。
//   兩邊位址大小寫不同，所以正規化成只剩十六進位數字再比。AirPods 走 JSON、巧控配件走 IORegistry，兩條都要留。
// #endregion
