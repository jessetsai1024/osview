//! IOReport：Apple 晶片的效能計數器。訂閱幾個群組、隔一段時間取兩次樣本、算差值，就能得到功耗與各時脈檔位的停留時間。

use std::collections::BTreeMap;
use std::ffi::c_void;

use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation_sys::array::{kCFTypeArrayCallBacks, CFArrayAppendValue, CFArrayCreateMutable, CFArrayRef};
use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::{
    CFDictionaryCreateMutableCopy, CFDictionaryGetCount, CFDictionaryRef, CFDictionarySetValue, CFMutableDictionaryRef,
};

use crate::ffi::*;

/// 一個頻道在一段時間內的讀值。
#[derive(Debug, Clone)]
pub enum Reading {
    /// 單一累計值（例如能量）的差值，附單位（mJ、uJ、nJ 等）。
    Simple { value: i64, unit: String },
    /// 各狀態（時脈檔位）的停留時間差值，依 IOReport 給的順序。
    States(Vec<(String, i64)>),
    /// 其他格式，只記格式代號。
    Other(u32),
}

/// 一個頻道的識別與讀值。
#[derive(Debug, Clone)]
pub struct Channel {
    /// 群組名，例如 "Energy Model"。
    pub group: String,
    /// 子群組名，可能是空字串。
    pub subgroup: String,
    /// 頻道名，例如 "CPU Energy"、"PCPU000"。
    pub name: String,
    /// 這段時間的讀值。
    pub reading: Reading,
}

/// 【行為】列出這台機器所有 IOReport 頻道，依（群組, 子群組）分組，值是該組的頻道名。不需要任何權限。
pub fn list_all() -> BTreeMap<(String, String), Vec<String>> {
    let mut out: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let all = unsafe { IOReportCopyAllChannels(0, 0) };
    if all.is_null() {
        return out;
    }
    array_for_each(dict_get(all, "IOReportChannels") as CFArrayRef, |ch| {
        let ch = ch as CFDictionaryRef;
        let key = unsafe { (cf_to_string(IOReportChannelGetGroup(ch)), cf_to_string(IOReportChannelGetSubGroup(ch))) };
        out.entry(key).or_default().push(cf_to_string(unsafe { IOReportChannelGetChannelName(ch) }));
    });
    unsafe { CFRelease(all as CFTypeRef) };
    out
}

/// 【職責】訂閱一組 IOReport 頻道並取樣。
/// 【生命週期】new 建立後可重複呼叫 sample_delta；整個行程用同一個即可，不釋放（探測工具只跑一次）。
pub struct Subscription {
    sub: *const c_void,
    channels: CFMutableDictionaryRef,
}

impl Subscription {
    /// 【行為】訂閱 groups 列出的（群組, 子群組）；子群組給 None 表示整個群組。不存在的組合會被略過。
    ///   全部都不存在時回 None。
    pub fn new(groups: &[(&str, Option<&str>)]) -> Option<Self> {
        let mut merged: CFMutableDictionaryRef = std::ptr::null_mut();
        for (g, sg) in groups {
            let g = CFString::new(g);
            let sg = sg.map(CFString::new);
            let ch = unsafe {
                IOReportCopyChannelsInGroup(
                    g.as_concrete_TypeRef(),
                    sg.as_ref().map_or(std::ptr::null(), |s| s.as_concrete_TypeRef()),
                    0,
                    0,
                    0,
                )
            };
            if ch.is_null() {
                continue;
            }
            if merged.is_null() {
                merged = ch;
            } else {
                unsafe {
                    IOReportMergeChannels(merged, ch, std::ptr::null());
                    CFRelease(ch as CFTypeRef);
                }
            }
        }
        if merged.is_null() {
            return None;
        }
        let channels = unsafe {
            let n = CFDictionaryGetCount(merged);
            let copy = CFDictionaryCreateMutableCopy(std::ptr::null(), n, merged);
            CFRelease(merged as CFTypeRef);
            copy
        };
        let mut subbed: CFMutableDictionaryRef = std::ptr::null_mut();
        let sub = unsafe { IOReportCreateSubscription(std::ptr::null(), channels, &mut subbed, 0, std::ptr::null()) };
        (!sub.is_null()).then_some(Self { sub, channels })
    }

    /// 【行為】從 IOReportCopyAllChannels 的全部頻道裡挑出 keep（群組, 子群組）為真的來訂閱；一個都沒挑到時回 None。
    ///   有些頻道（M5 的 ane 0／ane 1 中斷）用 IOReportCopyChannelsInGroup 拿不到，只有這條路找得到。
    pub fn from_all(keep: impl Fn(&str, &str) -> bool) -> Option<Self> {
        unsafe {
            let all = IOReportCopyAllChannels(0, 0);
            if all.is_null() {
                return None;
            }
            let channels = CFDictionaryCreateMutableCopy(std::ptr::null(), CFDictionaryGetCount(all), all);
            CFRelease(all as CFTypeRef);
            let key = CFString::new("IOReportChannels");
            let kept = CFArrayCreateMutable(std::ptr::null(), 0, &kCFTypeArrayCallBacks);
            let mut n = 0;
            array_for_each(dict_get(channels, "IOReportChannels") as CFArrayRef, |ch| {
                let c = ch as CFDictionaryRef;
                if keep(&cf_to_string(IOReportChannelGetGroup(c)), &cf_to_string(IOReportChannelGetSubGroup(c))) {
                    CFArrayAppendValue(kept, ch);
                    n += 1;
                }
            });
            CFDictionarySetValue(channels, key.as_concrete_TypeRef() as *const c_void, kept as *const c_void);
            CFRelease(kept as CFTypeRef);
            if n == 0 {
                CFRelease(channels as CFTypeRef);
                return None;
            }
            let mut subbed: CFMutableDictionaryRef = std::ptr::null_mut();
            let sub = IOReportCreateSubscription(std::ptr::null(), channels, &mut subbed, 0, std::ptr::null());
            (!sub.is_null()).then_some(Self { sub, channels })
        }
    }

    /// 【行為】只取一次樣本，回傳每個頻道開機以來的累計值（不是差值）。探測時用來看計數器有沒有在動。
    pub fn sample_raw(&self) -> Vec<Channel> {
        let a = unsafe { IOReportCreateSamples(self.sub, self.channels, std::ptr::null()) };
        let mut out = Vec::new();
        array_for_each(dict_get(a, "IOReportChannels") as CFArrayRef, |ch| out.push(read_channel(ch as CFDictionaryRef)));
        unsafe { CFRelease(a as CFTypeRef) };
        out
    }

    /// 【行為】取樣、睡 ms 毫秒、再取樣，回傳兩次之間每個頻道的差值。會阻塞呼叫端 ms 毫秒。
    pub fn sample_delta(&self, ms: u64) -> Vec<Channel> {
        let a = unsafe { IOReportCreateSamples(self.sub, self.channels, std::ptr::null()) };
        std::thread::sleep(std::time::Duration::from_millis(ms));
        let b = unsafe { IOReportCreateSamples(self.sub, self.channels, std::ptr::null()) };
        let d = unsafe { IOReportCreateSamplesDelta(a, b, std::ptr::null()) };
        let mut out = Vec::new();
        array_for_each(dict_get(d, "IOReportChannels") as CFArrayRef, |ch| out.push(read_channel(ch as CFDictionaryRef)));
        unsafe {
            CFRelease(a as CFTypeRef);
            CFRelease(b as CFTypeRef);
            CFRelease(d as CFTypeRef);
        }
        out
    }
}

fn read_channel(ch: CFDictionaryRef) -> Channel {
    unsafe {
        let group = cf_to_string(IOReportChannelGetGroup(ch));
        let subgroup = cf_to_string(IOReportChannelGetSubGroup(ch));
        let name = cf_to_string(IOReportChannelGetChannelName(ch));
        let format = IOReportChannelGetFormat(ch) & 0xff;
        let reading = match format {
            1 => Reading::Simple { value: IOReportSimpleGetIntegerValue(ch, 0), unit: cf_to_string(IOReportChannelGetUnitLabel(ch)) },
            2 => {
                let n = IOReportStateGetCount(ch);
                Reading::States((0..n).map(|i| (cf_to_string(IOReportStateGetNameForIndex(ch, i)), IOReportStateGetResidency(ch, i))).collect())
            }
            f => Reading::Other(f),
        };
        Channel { group, subgroup, name, reading }
    }
}

/// 【行為】把能量差值換算成瓦特：依單位（mJ／uJ／nJ）換成焦耳再除以秒數。單位不認得回 None。
pub fn watts(value: i64, unit: &str, seconds: f64) -> Option<f64> {
    let joules = match unit.trim() {
        "mJ" => value as f64 / 1e3,
        "uJ" => value as f64 / 1e6,
        "nJ" => value as f64 / 1e9,
        _ => return None,
    };
    Some(joules / seconds)
}

/// 【行為】讀 pmgr 裝置上所有 "voltage-states*" 表：每張表是一串（頻率, 電壓）對，頻率保留原始數值不換單位。
pub fn voltage_tables() -> BTreeMap<String, Vec<u32>> {
    let mut out = BTreeMap::new();
    for_each_service("AppleARMIODevice", |name, e| {
        if name != "pmgr" {
            return;
        }
        with_properties(e, |props| {
            dict_for_each(props, |k, v| {
                if !k.starts_with("voltage-states") {
                    return;
                }
                if let Some(bytes) = cf_data(v) {
                    let freqs = bytes.chunks_exact(8).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    out.insert(k, freqs);
                }
            });
        });
    });
    out
}

/// 【行為】由各狀態停留時間與頻率表算出平均時脈（與頻率表同單位）和忙碌比例（0～1）。
///   名稱是 IDLE、DOWN、OFF 的狀態算閒置；其餘依序對到 freqs 的第 0、1、2… 項。全閒置時平均時脈回 0。
pub fn average_frequency(states: &[(String, i64)], freqs: &[u32]) -> (f64, f64) {
    let total: i64 = states.iter().map(|(_, r)| *r).sum();
    let active: Vec<i64> = states
        .iter()
        .filter(|(n, _)| !matches!(n.as_str(), "IDLE" | "DOWN" | "OFF"))
        .map(|(_, r)| *r)
        .collect();
    let busy: i64 = active.iter().sum();
    if busy <= 0 || total <= 0 {
        return (0.0, 0.0);
    }
    let weighted: f64 = active.iter().enumerate().map(|(i, r)| *r as f64 * *freqs.get(i).unwrap_or(&0) as f64).sum();
    (weighted / busy as f64, busy as f64 / total as f64)
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 做法照 macmon：CopyChannelsInGroup → MergeChannels → MutableCopy → CreateSubscription，
//   取樣用 merged 那份頻道表（不是 subbed 回傳的那份）。格式代號 1=單值、2=狀態。
// #endregion
