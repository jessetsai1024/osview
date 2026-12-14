//! 實體連接埠與 USB 裝置：IORegistry 的 IOPort（USB-C、MagSafe 等，不需權限）與 IOUSBHostDevice。
//! 每個 USB 裝置往上找 UsbIOPort 屬性（XHCI 埠節點才有，值是「…/Port-USB-C@2」）就知道插在哪個埠。

use core_foundation::string::CFString;
use core_foundation_sys::array::{CFArrayGetTypeID, CFArrayRef};
use core_foundation_sys::base::{CFGetTypeID, CFTypeRef};
use core_foundation_sys::dictionary::CFDictionaryRef;

use crate::ffi::*;
use osview_model::{PortDisplay, PortInfo, PowerContract, UsbDevice};

/// 一個 USB 裝置與它所在的埠（埠的 Description，例如「Port-USB-C@2」；找不到時 None）。
pub(crate) struct LocatedDevice {
    pub port: Option<String>,
    pub device: UsbDevice,
}

/// 【行為】列出所有 USB 裝置（Hub 本身不列），各自標上所在的埠。
pub(crate) fn usb_devices() -> Vec<LocatedDevice> {
    let name_key = CFString::new("USB Product Name");
    let vendor_key = CFString::new("USB Vendor Name");
    let speed_key = CFString::new("UsbLinkSpeed");
    let class_key = CFString::new("bDeviceClass");
    let mut out = Vec::new();
    for dev in services("IOUSBHostDevice") {
        // bDeviceClass 9 是 Hub
        if cf_i64(dev.property(&class_key).get()) == Some(9) {
            continue;
        }
        let Some(name) = cf_string(dev.property(&name_key).get()).filter(|n| !n.is_empty()) else { continue };
        let port = cf_string(dev.search_parents("UsbIOPort").get()).and_then(|p| p.rsplit('/').next().map(str::to_string));
        out.push(LocatedDevice {
            port,
            device: UsbDevice {
                name,
                vendor: cf_string(dev.property(&vendor_key).get()).unwrap_or_default(),
                speed_bps: cf_i64(dev.property(&speed_key).get()).filter(|s| *s > 0).unwrap_or(0) as u64,
            },
        });
    }
    out
}

/// 【行為】列出所有實體連接埠（IOPort），依種類與編號排序，各自附上插著的 USB 裝置、正在輸出畫面的螢幕與協商的充電規格。
///   沒有任何 IOPort 時回空的。
pub(crate) fn read_ports() -> Vec<PortInfo> {
    let devices = usb_devices();
    let mut out = Vec::new();
    for port in services("IOPort") {
        let mut info: Option<PortInfo> = None;
        port.with_properties(|p| {
            let id = cf_string(dict_get(p, "Description")).or_else(|| cf_string(dict_get(p, "PortDescription"))).unwrap_or_default();
            if id.is_empty() {
                return;
            }
            info = Some(PortInfo {
                kind: cf_string(dict_get(p, "PortTypeDescription")).unwrap_or_else(|| kind_from_id(&id)),
                number: cf_i64(dict_get(p, "PortNumber")).unwrap_or(0).max(0) as u32,
                connected: cf_bool(dict_get(p, "ConnectionActive")).unwrap_or(false),
                transports: transports(dict_get(p, "TransportsActive")),
                supported: transports(dict_get(p, "TransportsSupported")),
                power_in: None,
                devices: devices.iter().filter(|d| d.port.as_deref() == Some(id.as_str())).map(|d| d.device.clone()).collect(),
                displays: Vec::new(),
                id,
            });
        });
        let Some(mut info) = info else { continue };
        info.power_in = power_contract(&port);
        info.displays = port_displays(&port);
        out.push(info);
    }
    out.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.number.cmp(&b.number)));
    out
}

/// 埠底下的 DisplayPort 傳輸節點（IOPortTransportStateDisplayPort）裡，Active 而且有 ProductName 的螢幕。
fn port_displays(port: &IoObject) -> Vec<PortDisplay> {
    let mut out = Vec::new();
    for t in port.children(c"IOService") {
        if !t.conforms_to(c"IOPortTransportStateDisplayPort") {
            continue;
        }
        t.with_properties(|p| {
            let name = cf_string(dict_get(p, "ProductName")).unwrap_or_default();
            if cf_bool(dict_get(p, "Active")) != Some(true) || name.trim().is_empty() {
                return;
            }
            out.push(PortDisplay {
                name: name.trim().to_string(),
                link: cf_string(dict_get(p, "LinkRateDescription")).unwrap_or_default(),
                lanes: cf_i64(dict_get(p, "LaneCount")).unwrap_or(0).max(0) as u32,
            });
        });
    }
    out
}

/// 「Port-USB-C@2」取出「USB-C」；格式不對時原樣回傳。
fn kind_from_id(id: &str) -> String {
    id.strip_prefix("Port-").and_then(|r| r.split('@').next()).unwrap_or(id).to_string()
}

/// TransportsActive／TransportsSupported 陣列轉字串清單，略過一定會有的 CC（設定通道）。
fn transports(v: CFTypeRef) -> Vec<String> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFArrayGetTypeID() } {
        return Vec::new();
    }
    let mut out = Vec::new();
    array_for_each(v as CFArrayRef, |t| {
        if let Some(s) = cf_string(t).filter(|s| s != "CC") {
            out.push(s);
        }
    });
    out
}

/// 埠底下「Power In」裡正在用的電源（有 WinningPowerSourceOption 的那個）協商出的規格；沒接充電器時 None。
fn power_contract(port: &IoObject) -> Option<PowerContract> {
    let key = CFString::new("WinningPowerSourceOption");
    for feature in port.children(c"IOService") {
        for source in feature.children(c"IOService") {
            let w = source.property(&key);
            if !is_dict(w.get()) {
                continue;
            }
            let d = w.get() as CFDictionaryRef;
            let get = |k: &str| cf_i64(dict_get(d, k)).filter(|v| *v > 0).map(|v| v as f32 / 1000.0);
            if let Some(watts) = get("Max Power (mW)") {
                return Some(PowerContract { watts, volts: get("Voltage (mV)").unwrap_or(0.0), amps: get("Max Current (mA)").unwrap_or(0.0) });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_kind_from_description() {
        assert_eq!(kind_from_id("Port-USB-C@2"), "USB-C");
        assert_eq!(kind_from_id("Port-MagSafe 3@1"), "MagSafe 3");
    }

    /// 有 IOPort 的機器：每個埠都有種類與 id，裝置所在的埠一定是列出來的某個埠。
    #[test]
    fn ports_are_consistent() {
        let ports = read_ports();
        let ids: Vec<&str> = ports.iter().map(|p| p.id.as_str()).collect();
        for p in &ports {
            assert!(!p.kind.is_empty() && !p.id.is_empty());
        }
        for d in usb_devices() {
            if let Some(port) = &d.port {
                if port.starts_with("Port-") && !ids.is_empty() {
                    assert!(ids.contains(&port.as_str()), "{port} 不在 {ids:?}");
                }
            }
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 MacBook Air M5（Mac17,3）：IOPort 有 Port-USB-C@1、Port-USB-C@2（AppleHPMInterfaceType10）與
//   Port-MagSafe 3@1（Type11）。MagSafe 的編號也是 1，所以埠用 Description 當 id，不能只用編號。
//   充電器接 MagSafe 時，Port-MagSafe 3@1/Power In/USB-PD 有 WinningPowerSourceOption（20 V、2.99 A、59.8 W）；
//   Brick ID 那個電源沒有。iPhone 15 接 USB-C 2：TransportsActive = CC、USB2，UsbLinkSpeed 480000000。
// 2026-12-14 M4 Mac mini（Mac16,10）：Port-HDMI@1（AppleHDMIPortController）、
//   USB-C@1／2／4 支援 Thunderbolt，USB-C@5／6 只有 USB 2／3（前面兩孔），沒有 USB-C@3。
//   螢幕名稱在埠的子節點 IOPortTransportStateDisplayPort 的 ProductName（HDMI 埠也是 DisplayPort 傳輸，
//   BranchDeviceID「pHDMIg」是內部轉接晶片）；LinkRateDescription「8.1 Gbps (HBR3)」、LaneCount 4。
//   這些節點也有 EDID 和螢幕序號，別整包轉出去。
// #endregion
