//! 內建 SSD 的 NVMe SMART：IOKit 的 IONVMeSMARTInterface 外掛（IOKit/storage/nvme/NVMeSMARTLibExternal.h），不需要 sudo。
//! 數字變化很慢，感測器執行緒每 SMART_INTERVAL 讀一次。

use std::ffi::c_void;
use std::time::Duration;

use core_foundation::string::CFString;
use core_foundation_sys::uuid::{CFUUIDBytes, CFUUIDGetConstantUUIDWithBytes, CFUUIDGetUUIDBytes, CFUUIDRef};

use crate::ffi::*;
use osview_model::SmartInfo;

/// 兩次讀取的間隔。
pub(crate) const SMART_INTERVAL: Duration = Duration::from_secs(60);

/// NVMe SMART / Health Information 記錄頁（512 位元組，NVMe 1.0c 5.10.1.2）；欄位同 NVMeSMARTData。
#[repr(C, packed)]
struct NvmeSmartData {
    critical_warning: u8,
    temperature: u16,
    available_spare: u8,
    available_spare_threshold: u8,
    percentage_used: u8,
    _reserved1: [u8; 26],
    data_units_read: [u64; 2],
    data_units_written: [u64; 2],
    host_read_commands: [u64; 2],
    host_write_commands: [u64; 2],
    controller_busy_time: [u64; 2],
    power_cycles: [u64; 2],
    power_on_hours: [u64; 2],
    unsafe_shutdowns: [u64; 2],
    media_errors: [u64; 2],
    num_error_info_log_entries: [u64; 2],
    _reserved2: [u8; 320],
}
const _: () = assert!(std::mem::size_of::<NvmeSmartData>() == 512);

type QueryInterface = unsafe extern "C" fn(*mut c_void, CFUUIDBytes, *mut *mut c_void) -> i32;
type Release = unsafe extern "C" fn(*mut c_void) -> u32;

/// IOCFPlugInInterface 的開頭（IUNKNOWN_C_GUTS），只用到 QueryInterface。
#[repr(C)]
struct PlugInVtbl {
    _reserved: *mut c_void,
    query_interface: QueryInterface,
    _add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    _release: Release,
}

/// IONVMeSMARTInterface 的開頭到 SMARTReadData。
#[repr(C)]
struct SmartVtbl {
    _reserved: *mut c_void,
    _query_interface: QueryInterface,
    _add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    release: Release,
    _version: u16,
    _revision: u16,
    smart_read_data: unsafe extern "C" fn(*mut c_void, *mut NvmeSmartData) -> i32,
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOCreatePlugInInterfaceForService(
        service: u32,
        plugin_type: CFUUIDRef,
        interface_type: CFUUIDRef,
        the_interface: *mut *mut *mut PlugInVtbl,
        the_score: *mut i32,
    ) -> i32;
    fn IODestroyPlugInInterface(interface: *mut *mut PlugInVtbl) -> i32;
}

fn uuid(b: [u8; 16]) -> CFUUIDRef {
    unsafe {
        CFUUIDGetConstantUUIDWithBytes(
            std::ptr::null(), b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
        )
    }
}

/// kIONVMeSMARTUserClientTypeID（AA0FA6F9-C2D6-457F-B10B-59A13253292F）。
const USER_CLIENT_TYPE: [u8; 16] = [0xAA, 0x0F, 0xA6, 0xF9, 0xC2, 0xD6, 0x45, 0x7F, 0xB1, 0x0B, 0x59, 0xA1, 0x32, 0x53, 0x29, 0x2F];
/// kIONVMeSMARTInterfaceID（CCD1DB19-FD9A-4DAF-BF95-12454B230AB6）。
const SMART_INTERFACE: [u8; 16] = [0xCC, 0xD1, 0xDB, 0x19, 0xFD, 0x9A, 0x4D, 0xAF, 0xBF, 0x95, 0x12, 0x45, 0x4B, 0x23, 0x0A, 0xB6];
/// kIOCFPlugInInterfaceID（C244E858-109C-11D4-91D4-0050E4C6426F）。
const PLUGIN_INTERFACE: [u8; 16] = [0xC2, 0x44, 0xE8, 0x58, 0x10, 0x9C, 0x11, 0xD4, 0x91, 0xD4, 0x00, 0x50, 0xE4, 0xC6, 0x42, 0x6F];

/// 【行為】讀內建 SSD（第一個標著 NVMe SMART Capable 的 IONVMeBlockStorageDevice）的 SMART；沒有或讀不到時 None。
pub(crate) fn read_smart() -> Option<SmartInfo> {
    let key = CFString::new("NVMe SMART Capable");
    let dev = services("IONVMeBlockStorageDevice").into_iter().find(|d| cf_bool(d.property(&key).get()) == Some(true))?;
    unsafe {
        let mut plug: *mut *mut PlugInVtbl = std::ptr::null_mut();
        let mut score = 0i32;
        let kr = IOCreatePlugInInterfaceForService(dev.raw(), uuid(USER_CLIENT_TYPE), uuid(PLUGIN_INTERFACE), &mut plug, &mut score);
        if kr != 0 || plug.is_null() {
            return None;
        }
        let mut smart: *mut *mut SmartVtbl = std::ptr::null_mut();
        let hr = ((**plug).query_interface)(plug as *mut c_void, CFUUIDGetUUIDBytes(uuid(SMART_INTERFACE)), &mut smart as *mut _ as *mut *mut c_void);
        let mut out = None;
        if hr == 0 && !smart.is_null() {
            let mut d: NvmeSmartData = std::mem::zeroed();
            if ((**smart).smart_read_data)(smart as *mut c_void, &mut d) == 0 {
                out = Some(to_info(&d));
            }
            ((**smart).release)(smart as *mut c_void);
        }
        IODestroyPlugInInterface(plug);
        out
    }
}

/// SMART 原始欄位換成畫面用的單位：溫度 K → °C，資料單位（1000 個 512 位元組）→ 位元組。
fn to_info(d: &NvmeSmartData) -> SmartInfo {
    let units = |v: [u64; 2]| v[0].saturating_mul(512_000);
    let temp = d.temperature;
    SmartInfo {
        critical_warning: d.critical_warning,
        temp_c: (temp > 0).then(|| temp as f32 - 273.15),
        available_spare: d.available_spare,
        spare_threshold: d.available_spare_threshold,
        percent_used: d.percentage_used,
        bytes_read: units(d.data_units_read),
        bytes_written: units(d.data_units_written),
        power_cycles: d.power_cycles[0],
        power_on_hours: d.power_on_hours[0],
        unsafe_shutdowns: d.unsafe_shutdowns[0],
        media_errors: d.media_errors[0],
        error_log_entries: d.num_error_info_log_entries[0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 有內建 NVMe 的機器：讀得到、數字在合理範圍。
    #[test]
    fn reads_smart_when_available() {
        let Some(s) = read_smart() else { return };
        eprintln!("{s:?}");
        assert!(s.available_spare <= 100);
        assert!(s.temp_c.is_none_or(|t| (-20.0..120.0).contains(&t)));
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 MacBook Air M5（APPLE SSD AP0512Z）：不用 sudo 讀得到（節點類別 IOEmbeddedNVMeBlockDevice）。
//   實測：已用壽命 0%、備用 100%（門檻 99%）、28 °C、讀 2.74 TB／寫 1.38 TB、通電 23 小時、開機 167 次、不正常關機 3、錯誤 0。
// #endregion
