//! 電池與充電資訊：IORegistry 的 AppleSmartBattery 節點（不需權限）。溫度不在這裡，由 sensors.rs 從 SMC 補上。

use core_foundation::string::CFString;
use core_foundation_sys::base::CFTypeRef;
use core_foundation_sys::dictionary::CFDictionaryRef;

use crate::ffi::*;
use osview_model::{BatterySample, ChargeState};

/// AvgTimeToEmpty／AvgTimeToFull 的「還在估算」值。
const TIME_UNKNOWN: i64 = 65535;

/// 【職責】持有 AppleSmartBattery 節點，每次只讀需要的幾個屬性（不拷貝整份屬性字典）。
/// 【生命週期】感測器啟動時找一次節點，之後一直持有；沒有電池的機型 open 回 None。
/// 【執行緒】只在感測器執行緒（或 --dump 時的呼叫端）上用。
pub(crate) struct BatteryReader {
    node: IoObject,
    installed: CFString,
    current: CFString,
    external: CFString,
    charging: CFString,
    fully: CFString,
    voltage: CFString,
    amperage: CFString,
    cycles: CFString,
    design_cycles: CFString,
    to_empty: CFString,
    to_full: CFString,
    battery_data: CFString,
    adapter: CFString,
    telemetry: CFString,
}

// SAFETY：CFString 鍵建好後不再修改、IoObject 是 Mach port；同一時間只由一條執行緒使用（外層有 Mutex）。
unsafe impl Send for BatteryReader {}

impl BatteryReader {
    /// 【行為】找 AppleSmartBattery 節點，且 BatteryInstalled 為真；找不到（桌上型 Mac）回 None。
    pub fn open() -> Option<BatteryReader> {
        let node = services("AppleSmartBattery").into_iter().next()?;
        let k = CFString::new;
        let r = BatteryReader {
            node,
            installed: k("BatteryInstalled"),
            current: k("CurrentCapacity"),
            external: k("ExternalConnected"),
            charging: k("IsCharging"),
            fully: k("FullyCharged"),
            voltage: k("Voltage"),
            amperage: k("Amperage"),
            cycles: k("CycleCount"),
            design_cycles: k("DesignCycleCount9C"),
            to_empty: k("AvgTimeToEmpty"),
            to_full: k("AvgTimeToFull"),
            battery_data: k("BatteryData"),
            adapter: k("AdapterDetails"),
            telemetry: k("PowerTelemetryData"),
        };
        r.flag(&r.installed).unwrap_or(false).then_some(r)
    }

    fn int(&self, key: &CFString) -> Option<i64> {
        cf_i64(self.node.property(key).get())
    }

    fn flag(&self, key: &CFString) -> Option<bool> {
        cf_bool(self.node.property(key).get())
    }

    /// 【行為】讀一次電池狀態；電池被拔掉（BatteryInstalled 變假）或電量讀不到時回 None。temp 一律是 None。
    pub fn read(&self) -> Option<BatterySample> {
        if !self.flag(&self.installed).unwrap_or(false) {
            return None;
        }
        let percent = self.int(&self.current)? as f32;
        let external = self.flag(&self.external).unwrap_or(false);
        let charging = self.flag(&self.charging).unwrap_or(false);
        let fully = self.flag(&self.fully).unwrap_or(false);
        let state = if external && fully {
            ChargeState::Full
        } else if charging {
            ChargeState::Charging
        } else if external {
            ChargeState::NotCharging
        } else {
            ChargeState::Discharging
        };
        let voltage = self.int(&self.voltage).unwrap_or(0) as f32 / 1000.0;
        let amperage_ma = self.int(&self.amperage).map_or(0, signed32) as f32;
        let minutes = |key: &CFString| self.int(key).filter(|m| (1..TIME_UNKNOWN).contains(m)).map(|m| m as u32);

        // mAh 欄位：新版 macOS 只放在巢狀的 BatteryData 裡，舊版在頂層；兩邊都試
        let data = self.node.property(&self.battery_data);
        let mah = |names: &[&str]| -> Option<u32> {
            names.iter().find_map(|n| {
                let inner = if is_dict(data.get()) { cf_i64(dict_get(data.get() as CFDictionaryRef, n)) } else { None };
                inner.or_else(|| self.int(&CFString::new(n))).filter(|v| *v > 0).map(|v| v as u32)
            })
        };

        let adapter = self.node.property(&self.adapter);
        let ad = |key: &str| -> CFTypeRef {
            if is_dict(adapter.get()) { dict_get(adapter.get() as CFDictionaryRef, key) } else { std::ptr::null() }
        };
        let telemetry = self.node.property(&self.telemetry);
        let adapter_input_w = if external && is_dict(telemetry.get()) {
            cf_i64(dict_get(telemetry.get() as CFDictionaryRef, "SystemPowerIn")).filter(|v| *v > 0).map(|mw| mw as f32 / 1000.0)
        } else {
            None
        };

        Some(BatterySample {
            percent: percent.clamp(0.0, 100.0),
            state,
            external,
            voltage,
            amperage_ma,
            remaining_mah: mah(&["AppleRawCurrentCapacity", "RemainingCapacity"]),
            full_mah: mah(&["AppleRawMaxCapacity", "FullChargeCapacity"]),
            design_mah: mah(&["DesignCapacity"]),
            cycle_count: self.int(&self.cycles).filter(|c| *c >= 0).map(|c| c as u32),
            design_cycles: self.int(&self.design_cycles).filter(|c| *c > 0).map(|c| c as u32),
            minutes_to_empty: if state == ChargeState::Discharging { minutes(&self.to_empty) } else { None },
            minutes_to_full: if state == ChargeState::Charging { minutes(&self.to_full) } else { None },
            temp: None,
            adapter_name: if external { cf_string(ad("Name")).filter(|s| !s.is_empty()) } else { None },
            adapter_watts: if external { cf_i64(ad("Watts")).filter(|w| *w > 0).map(|w| w as f32) } else { None },
            adapter_input_w,
        })
    }
}

/// 電流若被存成 32 位元無號數（負值變成 42 億多），轉回有號；本來就是 64 位元有號的值不變。
fn signed32(v: i64) -> i64 {
    if v > i32::MAX as i64 && v <= u32::MAX as i64 { v - (1i64 << 32) } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed32_wraps_unsigned_negative_current() {
        assert_eq!(signed32(-1200), -1200);
        assert_eq!(signed32(1500), 1500);
        assert_eq!(signed32(u32::MAX as i64 - 1199), -1200);
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 Mac17,3（macOS 27.2）實測：頂層有 CurrentCapacity（%）、Voltage（mV）、Amperage（mA）、CycleCount、
//   DesignCycleCount9C、IsCharging、ExternalConnected、FullyCharged；mAh 只在 BatteryData 字典。
//   接著電源、電量 90% 時 IsCharging=No、ChargerData.NotChargingReason 非 0（推測是充電上限），意義沒驗證，所以不解讀。
//   SMC 的 PPBR 在 Amperage=0 時讀到 1.3，意義不明，沒用。放電與充電中的 Amperage 正負號尚未在實機上驗證。
// #endregion
