//! PMP（電源管理處理器）的 IOReport 頻寬統計：各單元送進晶片內部匯流排的讀寫頻寬（AF BW），
//! 以及記憶體控制器實際讀寫 DRAM 的總量（DCS BW 的 AMCC）。M5 的 Neural Engine 活動量也從這裡來。
//! PMP 每讀一次約 12～14 毫秒，所以只由感測器執行緒每秒讀一次（計數器本身是連續累計的，100 毫秒的差值也有意義）。

use std::ffi::c_void;
use std::time::Instant;

use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation_sys::array::{
    kCFTypeArrayCallBacks, CFArrayAppendValue, CFArrayCreateMutable, CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef,
};
use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::{
    CFDictionaryCreateMutableCopy, CFDictionaryGetCount, CFDictionaryRef, CFDictionarySetValue, CFMutableDictionaryRef,
};

use crate::ffi::*;

/// PMP 頻寬計數器的取樣頻率（次/秒）。頻寬頻道只有「各檔位停留幾次取樣」，沒有閒置檔，換算平均頻寬要除以它。
/// M5 實測：飽和的頻道每秒都是 4395～4417 次；用它換算的 AMCC 與實際 memcpy 速率差約 3%。別的晶片沒驗證過。
const TICKS_PER_SEC: f64 = 4400.0;

/// 一個頻道的角色。
#[derive(Clone, Debug, PartialEq)]
enum Role {
    /// AF BW 的「<單元> RD+WR」；字串是單元名（例如 "EACC0"、"AGX"）。
    Unit(String),
    /// DCS BW 的 AMCC RD（DRAM 讀取總量）。
    TotalRead,
    /// DCS BW 的 AMCC WR（DRAM 寫入總量）。
    TotalWrite,
    /// DCS BW 的 AMCC RD+WR（DRAM 讀寫總量）。
    Total,
    Ignore,
}

/// 一個頻道的解讀計畫：角色與各檔位代表的頻寬（GB/s，從狀態名「   4GB/s」解析）。
struct Plan {
    role: Role,
    bins: Vec<f64>,
}

/// 一個單元這段時間的平均頻寬。
#[derive(Clone, Debug)]
pub(crate) struct UnitBandwidth {
    /// PMP 的單元名，例如 "EACC0"、"PACC0"、"AGX"、"ANE0"、"ANS"。
    pub name: String,
    /// 平均頻寬（GB/s，讀＋寫）。
    pub gbps: f32,
    /// 是否碰到計數器刻度上限（最高一檔），實際可能更高。
    pub clipped: bool,
    /// 這段時間有流量（至少最低一檔）的取樣次數，每秒最多約 TICKS_PER_SEC。
    pub ticks_per_sec: f32,
    /// 這段時間流量高於最低一檔的取樣次數（每秒）；單元只開著待命時會一直落在最低一檔，這個數字不算它。
    pub busy_ticks_per_sec: f32,
}

/// 一次 PMP 取樣的結果（這次與上次之間）。
#[derive(Clone, Debug, Default)]
pub(crate) struct PmpReading {
    /// DRAM 讀寫總量（GB/s）；沒有 AMCC 頻道時 None。
    pub total_gbps: Option<f32>,
    /// DRAM 讀取（GB/s）。
    pub read_gbps: Option<f32>,
    /// DRAM 寫入（GB/s）。
    pub write_gbps: Option<f32>,
    /// 總量是否碰到刻度上限。
    pub total_clipped: bool,
    /// 各單元（依 PMP 給的順序）。
    pub units: Vec<UnitBandwidth>,
}

impl PmpReading {
    /// Neural Engine 這段時間在大量讀寫記憶體的時間比例（%，ANE0 流量高於最低一檔的取樣數 ÷ 取樣頻率，最多 100）；
    ///   沒有這個單元時 None。只開著待命時是 0；M4 實測跟 powermetrics 的 ANE 耗電成正比。
    /// 【設計備註】刻意不用 active_percent：Neural Engine 做完工作後會開著待命好幾秒，那段時間流量一直落在最低一檔，
    ///   算進去的話只要有一點工作就一直是 100%。
    pub fn ane_active_percent(&self) -> Option<f32> {
        self.units.iter().find(|u| u.name == "ANE0").map(|u| (u.busy_ticks_per_sec as f64 / TICKS_PER_SEC * 100.0).min(100.0) as f32)
    }

    /// 某個單元這段時間有在讀寫記憶體的時間比例（%，有流量的取樣數 ÷ 取樣頻率，最多 100）；沒有這個單元時 None。
    pub fn active_percent(&self, unit: &str) -> Option<f32> {
        self.units.iter().find(|u| u.name == unit).map(|u| (u.ticks_per_sec as f64 / TICKS_PER_SEC * 100.0).min(100.0) as f32)
    }
}

/// 【職責】訂閱 PMP 的 AF BW（各單元 RD+WR）與 DCS BW（AMCC 讀、寫、讀寫）頻道，每次 sample 跟上一次算差值。
/// 【生命週期】open 時取第一份樣本；之後每次 sample 回傳這次與上次之間的結果。Drop 時釋放樣本、頻道表與訂閱。
/// 【執行緒】只在感測器執行緒（或 --dump 的呼叫端）上用，外層有 Mutex。
pub(crate) struct PmpReader {
    sub: *const c_void,
    channels: CFMutableDictionaryRef,
    prev: Option<(CFDictionaryRef, Instant)>,
    plans: Vec<Plan>,
    key_channels: CFString,
}

// SAFETY：訂閱與 CF 物件只由持有者那一條執行緒使用（外層 Mutex 保證同時只有一個呼叫端）。
unsafe impl Send for PmpReader {}

fn wanted(subgroup: &str, name: &str) -> bool {
    let n = name.trim();
    match subgroup {
        "AF BW" => n.ends_with(" RD+WR"),
        "DCS BW" => matches!(n, "AMCC RD" | "AMCC WR" | "AMCC RD+WR"),
        _ => false,
    }
}

fn classify(subgroup: &str, name: &str) -> Role {
    let n = name.trim();
    match (subgroup, n) {
        ("DCS BW", "AMCC RD") => Role::TotalRead,
        ("DCS BW", "AMCC WR") => Role::TotalWrite,
        ("DCS BW", "AMCC RD+WR") => Role::Total,
        ("AF BW", _) => n.strip_suffix(" RD+WR").map_or(Role::Ignore, |u| Role::Unit(u.to_string())),
        _ => Role::Ignore,
    }
}

/// 狀態名「   4GB/s」換成 4.0；解析不了回 0（那一檔不計）。
fn parse_bin(name: &str) -> f64 {
    name.trim().strip_suffix("GB/s").and_then(|v| v.trim().parse().ok()).unwrap_or(0.0)
}

impl PmpReader {
    /// 【行為】訂閱 PMP 的 AF BW 與 DCS BW 裡要的頻道並取第一份樣本；沒有 PMP、一條都沒訂到時回 None。約十幾毫秒。
    pub fn open() -> Option<PmpReader> {
        unsafe {
            let mut merged: CFMutableDictionaryRef = std::ptr::null_mut();
            for sg in ["AF BW", "DCS BW"] {
                let g = CFString::new("PMP");
                let sg = CFString::new(sg);
                let ch = IOReportCopyChannelsInGroup(g.as_concrete_TypeRef(), sg.as_concrete_TypeRef(), 0, 0, 0);
                if ch.is_null() {
                    continue;
                }
                if merged.is_null() {
                    merged = ch;
                } else {
                    IOReportMergeChannels(merged, ch, std::ptr::null());
                    CFRelease(ch as CFTypeRef);
                }
            }
            if merged.is_null() {
                return None;
            }
            let channels = CFDictionaryCreateMutableCopy(std::ptr::null(), CFDictionaryGetCount(merged), merged);
            CFRelease(merged as CFTypeRef);
            if channels.is_null() {
                return None;
            }
            let key = CFString::new("IOReportChannels");
            let all = dict_get_cf(channels, &key) as CFArrayRef;
            let kept = CFArrayCreateMutable(std::ptr::null(), 0, &kCFTypeArrayCallBacks);
            let mut count = 0usize;
            array_for_each(all, |ch| {
                let c = ch as CFDictionaryRef;
                if wanted(&cf_to_string(IOReportChannelGetSubGroup(c)), &cf_to_string(IOReportChannelGetChannelName(c))) {
                    CFArrayAppendValue(kept, ch);
                    count += 1;
                }
            });
            CFDictionarySetValue(channels, key.as_concrete_TypeRef() as *const c_void, kept as *const c_void);
            CFRelease(kept as CFTypeRef);
            let mut subbed: CFMutableDictionaryRef = std::ptr::null_mut();
            let sub = if count > 0 {
                IOReportCreateSubscription(std::ptr::null(), channels, &mut subbed, 0, std::ptr::null())
            } else {
                std::ptr::null()
            };
            let empty = !subbed.is_null() && {
                let arr = dict_get_cf(subbed as CFDictionaryRef, &key) as CFArrayRef;
                let e = !arr.is_null() && CFArrayGetCount(arr) == 0;
                CFRelease(subbed as CFTypeRef);
                e
            };
            if sub.is_null() || empty {
                if !sub.is_null() {
                    CFRelease(sub as CFTypeRef);
                }
                CFRelease(channels as CFTypeRef);
                return None;
            }
            let mut r = PmpReader { sub, channels, prev: None, plans: Vec::new(), key_channels: key };
            let first = IOReportCreateSamples(r.sub, r.channels, std::ptr::null());
            if !first.is_null() {
                r.prev = Some((first, Instant::now()));
            }
            Some(r)
        }
    }

    /// 【行為】取一份新樣本，回傳它與上一份之間的平均頻寬，並把新樣本留作下次的基準。
    ///   第一次（或上一份失敗）沒有基準時回 None；間隔太短（不到 0.2 秒，PMP 還沒更新）也回 None、不換基準。
    pub fn sample(&mut self) -> Option<PmpReading> {
        if self.prev.as_ref().is_some_and(|(_, t)| t.elapsed().as_secs_f64() < 0.2) {
            return None;
        }
        let cur = unsafe { IOReportCreateSamples(self.sub, self.channels, std::ptr::null()) };
        let now = Instant::now();
        let prev = self.prev.take();
        if !cur.is_null() {
            self.prev = Some((cur, now));
        }
        let (prev, t0) = prev?;
        let _prev_guard = CfOwned(prev as CFTypeRef);
        if cur.is_null() {
            return None;
        }
        let seconds = now.duration_since(t0).as_secs_f64();
        let delta = CfOwned(unsafe { IOReportCreateSamplesDelta(prev, cur, std::ptr::null()) } as CFTypeRef);
        if delta.get().is_null() {
            return None;
        }
        let arr = dict_get_cf(delta.get() as CFDictionaryRef, &self.key_channels) as CFArrayRef;
        if arr.is_null() {
            return None;
        }
        let n = unsafe { CFArrayGetCount(arr) } as usize;
        if self.plans.len() != n {
            self.resolve(arr);
        }
        let ticks = TICKS_PER_SEC * seconds;
        let mut out = PmpReading::default();
        for i in 0..n {
            let plan = &self.plans[i];
            if plan.role == Role::Ignore {
                continue;
            }
            let ch = unsafe { CFArrayGetValueAtIndex(arr, i as isize) } as CFDictionaryRef;
            let count = unsafe { IOReportStateGetCount(ch) }.max(0) as usize;
            if count != plan.bins.len() {
                self.plans.clear();
                return None;
            }
            let (mut sum, mut active, mut busy, mut top) = (0f64, 0f64, 0f64, 0f64);
            for (s, bin) in plan.bins.iter().enumerate() {
                let r = unsafe { IOReportStateGetResidency(ch, s as i32) }.max(0) as f64;
                sum += r * bin;
                active += r;
                if s > 0 {
                    busy += r;
                }
                if s + 1 == plan.bins.len() {
                    top = r;
                }
            }
            let gbps = (sum / ticks) as f32;
            // 過半的有流量取樣落在最高一檔，就當作碰到刻度上限
            let clipped = active > 0.0 && top * 2.0 >= active;
            match &plan.role {
                Role::Unit(name) => out.units.push(UnitBandwidth {
                    name: name.clone(),
                    gbps,
                    clipped,
                    ticks_per_sec: (active / seconds) as f32,
                    busy_ticks_per_sec: (busy / seconds) as f32,
                }),
                Role::Total => {
                    out.total_gbps = Some(gbps);
                    out.total_clipped = clipped;
                }
                Role::TotalRead => out.read_gbps = Some(gbps),
                Role::TotalWrite => out.write_gbps = Some(gbps),
                Role::Ignore => {}
            }
        }
        Some(out)
    }

    fn resolve(&mut self, arr: CFArrayRef) {
        let mut plans = Vec::new();
        array_for_each(arr, |ch| {
            let c = ch as CFDictionaryRef;
            let (subgroup, name, format) = unsafe {
                (
                    cf_to_string(IOReportChannelGetSubGroup(c)),
                    cf_to_string(IOReportChannelGetChannelName(c)),
                    IOReportChannelGetFormat(c) & 0xff,
                )
            };
            let role = if format == 2 { classify(&subgroup, &name) } else { Role::Ignore };
            let bins = if role == Role::Ignore {
                Vec::new()
            } else {
                let n = unsafe { IOReportStateGetCount(c) };
                (0..n).map(|i| parse_bin(&cf_to_string(unsafe { IOReportStateGetNameForIndex(c, i) }))).collect()
            };
            plans.push(Plan { role, bins });
        });
        self.plans = plans;
    }
}

impl Drop for PmpReader {
    fn drop(&mut self) {
        unsafe {
            if let Some((p, _)) = self.prev.take() {
                CFRelease(p as CFTypeRef);
            }
            CFRelease(self.channels as CFTypeRef);
            CFRelease(self.sub as CFTypeRef);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bin_names_and_roles() {
        assert_eq!(parse_bin("   4GB/s"), 4.0);
        assert_eq!(parse_bin("  32GB/s"), 32.0);
        assert_eq!(parse_bin("IDLE"), 0.0);
        assert_eq!(classify("AF BW", "ANE0 RD+WR"), Role::Unit("ANE0".into()));
        assert_eq!(classify("DCS BW", "AMCC RD+WR"), Role::Total);
        assert!(wanted("AF BW", "AGX RD+WR") && !wanted("AF BW", "AGX RD") && !wanted("DCS BW", "AGX RD+WR"));
    }

    /// 這台機器有 PMP 時：訂得到、隔一秒取得到總量與至少一個單元。
    #[test]
    fn reads_bandwidth_when_pmp_exists() {
        let Some(mut r) = PmpReader::open() else { return };
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let reading = r.sample().expect("PMP 沒有差值");
        eprintln!("{reading:?}");
        assert!(reading.total_gbps.is_some() && !reading.units.is_empty());
    }

    /// 手動跑：一次 sample 的耗時。
    #[test]
    #[ignore]
    fn bench_sample() {
        let mut r = PmpReader::open().expect("沒有 PMP");
        let mut acc = 0.0;
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(1000));
            let t = Instant::now();
            let _ = r.sample();
            acc += t.elapsed().as_secs_f64();
        }
        eprintln!("PMP sample 平均 {:.2} ms", acc / 5.0 * 1000.0);
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 M5（Mac17,3）校正（AMCC 檔位 4～128 GB/s 每 4 一檔；單元檔位 1～32 GB/s）：
//   - 高流量準：memcpy 107／123 GB/s 時 AMCC 算出 103／120；只讀 82.6 GB/s 時 AMCC RD 80.5、WR 4.0（讀寫分得開）。
//   - 低流量粗：沒有零流量檔，閒置 AMCC 讀、寫各約 2.7（地板）；忙等 8 GB/s memcpy 時讀寫各 7.2（實際各 4）。
//     所以畫面上低於一檔的數字顯示「< 4」「< 1」。
//   - 單元：E 核心限速 1／5／15 GB/s 時 EACC0 增加 0.91／4.77／13.1（準）；P 核心忙等 2 GB/s 時 PACC0 1.94（準）、
//     8 GB/s 時只有 4.48（原因不明，猜是 16 MB L2 吃掉一部分）；不限速時 PACC0 卡在 32。單元用 AF BW、總量用 DCS AMCC。
//     DCS 的 EACC0 比 AF 低（15 GB/s 時 10.9 vs 13.1），猜是命中晶片快取沒到 DRAM，沒驗證。
// 2026-12-14 M4 Mac mini 的取樣頻率：AMCC 每秒 4451～4461 次（M5 是 4395～4417），TICKS_PER_SEC 4400 兩台都能用。
// 2026-12-14 M4 跟 sudo powermetrics 的 ANE Power 對照（Vision 圖片分類，忙 0.1／0.25／0.5／全速）：
//   ANE0 全部檔位的時間比例一律約 100%，停工後 ANE 耗電只剩 7 mW 仍顯示 100% 約 5 秒（開著待命，流量落在最低一檔 1 GB/s）。
//   去掉最低檔後是 3／9／17.5／47%，ANE 耗電約 25／66／140／400 mW，比值穩定在 7～8，所以 ane_active_percent 改成去掉最低檔。
//   媒體引擎（AVE／AVD／MSR）仍用 active_percent：ffmpeg 硬體編碼 4K HEVC 時 AVE 全部 100%、去掉最低檔 97%，
//   硬體解碼時 AVD 5%、MSR 8～9%，兩種算法幾乎一樣；停下來的下一秒就是 0%，沒有 ANE 那種待命問題，不用改。
// 2026-12-13 單元名只驗證過 EACC0／PACC0（CPU 叢集）、AGX（GPU）、ANE0、ANS（SSD 控制器）；ISP、DISP、AVE 等是依名稱推測。
// #endregion
