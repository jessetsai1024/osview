//! IOReport（Apple 晶片的私有效能計數器）：訂閱時脈檔位、GPU 能量、Neural Engine 活動這幾組頻道，
//! 每次取樣跟上一次的樣本算差值，換成各核心／叢集／GPU 的平均時脈、GPU 瓦數與 ANE 活動量。
//! ANE 活動量主要用「ane 0」中斷次數（M4）。M5 的 ane 0 會在訂閱時被系統丟掉，改用 PMP 的 ANE0 記憶體頻寬取樣數；
//! PMP 每讀一次要多約 12 毫秒，所以不放進主訂閱，由感測器執行緒用 ane_traffic() 另開的小訂閱每秒讀一次。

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

/// 【職責】各時脈表（MHz）：效能核心、節能核心、GPU。來自 IORegistry pmgr 節點的 voltage-states 表，啟動時讀一次。
#[derive(Clone, Debug, Default)]
pub(crate) struct FreqTables {
    /// 節能核心時脈表（MHz，由低到高）。
    pub e: Vec<f32>,
    /// 效能核心時脈表（MHz，由低到高）。
    pub p: Vec<f32>,
    /// GPU 時脈表（MHz）；第 0 檔對應 GPUPH 的 OFF 狀態，是 0。
    pub gpu: Vec<f32>,
}

impl FreqTables {
    /// 【行為】讀 pmgr 節點的時脈表：E = voltage-states1-sram、P = voltage-states5-sram、GPU = voltage-states9。
    ///   每張表是（頻率, 電壓）各 4 位元組的配對，只取頻率；單位自動判斷（最大值超過 1e7 視為 Hz，否則 kHz），一律換成 MHz。
    ///   讀不到的表是空的。
    pub fn load() -> FreqTables {
        let mut t = FreqTables::default();
        for e in services("AppleARMIODevice") {
            if entry_name(&e) != "pmgr" {
                continue;
            }
            e.with_properties(|props| {
                let read = |k: &str| -> Vec<f32> {
                    let Some(bytes) = cf_data(dict_get(props, k)) else { return Vec::new() };
                    let raw: Vec<u32> = bytes.chunks_exact(8).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    let max = raw.iter().copied().max().unwrap_or(0);
                    let div = if max > 10_000_000 { 1_000_000.0 } else { 1_000.0 };
                    raw.iter().map(|&f| f as f32 / div).collect()
                };
                t.e = read("voltage-states1-sram");
                t.p = read("voltage-states5-sram");
                t.gpu = read("voltage-states9");
            });
            break;
        }
        t
    }

    /// 表裡的最大值（MHz）；空表回 None。
    pub fn max(v: &[f32]) -> Option<f32> {
        v.iter().copied().fold(None, |m, x| Some(m.map_or(x, |m: f32| m.max(x))))
    }
}

/// 一個頻道在取樣時扮演的角色；Ignore 的頻道（例如 ECPM、PCPM）直接跳過。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    CoreE(usize),
    CoreP(usize),
    ClusterE,
    ClusterP,
    Gpu,
    /// GPU 能量；值乘上 scale 是焦耳。
    GpuEnergy(f64),
    AneIrq,
    /// PMP「AF BW」的 ANE0 RD+WR：各頻寬檔位的停留取樣數，加總就是這段時間 ANE 有在存取記憶體的取樣數。
    AneTraffic,
    Ignore,
}

/// 一個頻道的解讀計畫：角色，以及（狀態型頻道）每個狀態對應的時脈（MHz；閒置狀態是 None）。
struct Plan {
    role: Role,
    freqs: Vec<Option<f32>>,
}

/// 一次 IOReport 取樣的結果（這次與上次樣本之間）。時脈只算忙碌的時間；整段都閒置時是 0。
#[derive(Clone, Debug, Default)]
pub(crate) struct Reading {
    /// 節能核心各自的平均時脈（MHz），以叢集內順序（ECPU0、ECPU1…）為索引。
    pub e_core_mhz: Vec<f32>,
    /// 效能核心各自的平均時脈（MHz），以叢集內順序為索引。
    pub p_core_mhz: Vec<f32>,
    /// 節能核心叢集平均時脈（MHz）；沒有這個頻道時 None。
    pub e_cluster_mhz: Option<f32>,
    /// 效能核心叢集平均時脈（MHz）；沒有這個頻道時 None。
    pub p_cluster_mhz: Option<f32>,
    /// GPU 平均時脈（MHz，只算有開的時間）；沒有 GPUPH 頻道時 None。
    pub gpu_mhz: Option<f32>,
    /// GPU 功耗（瓦）；沒有 GPU Energy 頻道時 None。
    pub gpu_watts: Option<f32>,
    /// Neural Engine 每秒中斷次數；沒有 ane 0 頻道時 None。
    pub ane_per_sec: Option<f32>,
    /// Neural Engine 每秒記憶體存取取樣數（PMP AF BW 的 ANE0 RD+WR）；只有 ane_traffic() 的訂閱會有，其他是 None。
    pub ane_traffic_per_sec: Option<f32>,
}

/// 【職責】訂閱需要的 IOReport 頻道並逐次取樣；每次 sample 都跟「上一次的樣本」算差值，不在裡面睡。
/// 【生命週期】new 建立時先取第一份樣本；之後每次 sample 回傳這次與上次之間的結果。Drop 時釋放保留的樣本與頻道表。
/// 【執行緒】同一時間只能一條執行緒用（取樣執行緒或 sample_once 的呼叫端）。
/// 【設計備註】訂閱前先把頻道表裁到只剩要的頻道（Energy Model 有 175 個，只要 GPU Energy），省取樣時間。
///   頻道在差值陣列裡的位置第一次解讀後就記下角色與狀態對應，之後每次只讀數字，不再建字串。
pub(crate) struct Reporter {
    sub: *const c_void,
    channels: CFMutableDictionaryRef,
    prev: Option<(CFDictionaryRef, Instant)>,
    plans: Vec<Plan>,
    tables: FreqTables,
    key_channels: CFString,
}

// SAFETY：IOReport 的訂閱與 CF 物件只由持有 Reporter 的那一條執行緒使用（見【執行緒】）；搬到另一條執行緒後原執行緒不再碰它。
unsafe impl Send for Reporter {}

const GROUPS: [(&str, Option<&str>); 5] = [
    ("CPU Stats", Some("CPU Complex Performance States")),
    ("CPU Stats", Some("CPU Core Performance States")),
    ("GPU Stats", Some("GPU Performance States")),
    ("Energy Model", None),
    ("Interrupt Statistics (by index)", Some("ane 0")),
];

/// ane 0 中斷次數的群組（單獨訂閱用來判斷這台機器訂不訂得到）。
const ANE_IRQ_GROUP: [(&str, Option<&str>); 1] = [("Interrupt Statistics (by index)", Some("ane 0"))];
/// PMP 記憶體頻寬的群組（只取 ANE0 RD+WR 一條）。
const ANE_TRAFFIC_GROUP: [(&str, Option<&str>); 1] = [("PMP", Some("AF BW"))];

/// 是不是 ane 0 的中斷次數頻道。
fn is_ane_irq(group: &str, subgroup: &str, name: &str) -> bool {
    group == "Interrupt Statistics (by index)" && subgroup == "ane 0" && name.trim() == "First Level Interrupt Handler Count"
}

/// 是不是 PMP 的 ANE0 記憶體頻寬頻道。
fn is_ane_traffic(group: &str, subgroup: &str, name: &str) -> bool {
    group == "PMP" && subgroup == "AF BW" && name.trim() == "ANE0 RD+WR"
}

/// 要不要保留這個頻道（訂閱前裁頻道表用）。
fn wanted(group: &str, subgroup: &str, name: &str) -> bool {
    match group {
        "CPU Stats" => subgroup == "CPU Complex Performance States" || subgroup == "CPU Core Performance States",
        "GPU Stats" => subgroup == "GPU Performance States" && name == "GPUPH",
        "Energy Model" => name == "GPU Energy",
        "Interrupt Statistics (by index)" => is_ane_irq(group, subgroup, name),
        "PMP" => is_ane_traffic(group, subgroup, name),
        _ => false,
    }
}

impl Reporter {
    /// 【行為】訂閱 GROUPS 裡存在的頻道（裁到只剩 wanted 的），並取第一份樣本。一個要的頻道都沒有、或訂閱失敗時回 None。
    pub fn new(tables: FreqTables) -> Option<Reporter> {
        Self::with_groups(tables, &GROUPS)
    }

    /// 【行為】這台機器訂不訂得到 ane 0 的中斷次數（M4 可以；M5 列得出頻道但訂閱時會被丟掉）。會建一個臨時訂閱，約數毫秒。
    pub fn ane_irq_available() -> bool {
        Self::with_groups(FreqTables::default(), &ANE_IRQ_GROUP).is_some()
    }

    /// 【行為】只訂閱 PMP 的 ANE0 記憶體頻寬一條；之後 sample(0, 0) 只會填 ane_traffic_per_sec。沒有這個頻道時 None。
    ///   每次 sample 約 12 毫秒（PMP 讀取本身就慢），只適合每秒一次這種低頻呼叫。
    pub fn ane_traffic() -> Option<Reporter> {
        Self::with_groups(FreqTables::default(), &ANE_TRAFFIC_GROUP)
    }

    fn with_groups(tables: FreqTables, groups: &[(&str, Option<&str>)]) -> Option<Reporter> {
        unsafe {
            let mut merged: CFMutableDictionaryRef = std::ptr::null_mut();
            for &(g, sg) in groups {
                let g = CFString::new(g);
                let sg = sg.map(CFString::new);
                let ch = IOReportCopyChannelsInGroup(
                    g.as_concrete_TypeRef(),
                    sg.as_ref().map_or(std::ptr::null(), |s| s.as_concrete_TypeRef()),
                    0,
                    0,
                    0,
                );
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
            // 裁頻道表
            let key = CFString::new("IOReportChannels");
            let all = dict_get_cf(channels, &key) as CFArrayRef;
            let kept = CFArrayCreateMutable(std::ptr::null(), 0, &kCFTypeArrayCallBacks);
            let mut count = 0usize;
            array_for_each(all, |ch| {
                let c = ch as CFDictionaryRef;
                let g = cf_to_string(IOReportChannelGetGroup(c));
                let sg = cf_to_string(IOReportChannelGetSubGroup(c));
                let n = cf_to_string(IOReportChannelGetChannelName(c));
                if wanted(&g, &sg, &n) {
                    CFArrayAppendValue(kept, ch);
                    count += 1;
                }
            });
            if count == 0 {
                CFRelease(kept as CFTypeRef);
                CFRelease(channels as CFTypeRef);
                return None;
            }
            CFDictionarySetValue(channels, key.as_concrete_TypeRef() as *const c_void, kept as *const c_void);
            CFRelease(kept as CFTypeRef);

            let mut subbed: CFMutableDictionaryRef = std::ptr::null_mut();
            let sub = IOReportCreateSubscription(std::ptr::null(), channels, &mut subbed, 0, std::ptr::null());
            // 系統會默默丟掉訂不到的頻道（M5 的 ane 0）；回傳的訂閱清單明確是空的才當失敗，拿不到清單時照舊當成功
            let empty = if subbed.is_null() {
                false
            } else {
                let arr = dict_get_cf(subbed as CFDictionaryRef, &key) as CFArrayRef;
                let empty = !arr.is_null() && CFArrayGetCount(arr) == 0;
                CFRelease(subbed as CFTypeRef);
                empty
            };
            if sub.is_null() || empty {
                if !sub.is_null() {
                    CFRelease(sub as CFTypeRef);
                }
                CFRelease(channels as CFTypeRef);
                return None;
            }
            let mut r = Reporter { sub, channels, prev: None, plans: Vec::new(), tables, key_channels: key };
            let first = IOReportCreateSamples(r.sub, r.channels, std::ptr::null());
            if !first.is_null() {
                r.prev = Some((first, Instant::now()));
            }
            Some(r)
        }
    }

    /// 【行為】取一份新樣本，回傳它與上一份之間的結果，並把新樣本留作下次的基準。
    ///   e_cores、p_cores 是各叢集的核心數（決定 e_core_mhz、p_core_mhz 的長度）。
    ///   第一次（或上一份取樣失敗）時沒有基準，回 None；兩份樣本間隔是 0、或某頻道的狀態數跟當初解讀時不同（下次會重新解讀）時也回 None。
    pub fn sample(&mut self, e_cores: usize, p_cores: usize) -> Option<Reading> {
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
        if seconds <= 0.0 {
            return None;
        }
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
            self.resolve(arr, e_cores, p_cores);
        }
        let mut out = Reading { e_core_mhz: vec![0.0; e_cores], p_core_mhz: vec![0.0; p_cores], ..Default::default() };
        // （加權時脈和, 忙碌時間）；叢集可能不只一個頻道（多叢集晶片），合併計算
        let (mut ec, mut pc) = (None::<(f64, f64)>, None::<(f64, f64)>);
        for i in 0..n {
            let ch = unsafe { CFArrayGetValueAtIndex(arr, i as isize) } as CFDictionaryRef;
            let plan = &self.plans[i];
            match plan.role {
                Role::Ignore => {}
                Role::GpuEnergy(scale) => {
                    let v = unsafe { IOReportSimpleGetIntegerValue(ch, 0) };
                    out.gpu_watts = Some((v as f64 * scale / seconds) as f32);
                }
                Role::AneIrq => {
                    let v = unsafe { IOReportSimpleGetIntegerValue(ch, 0) };
                    out.ane_per_sec = Some((v.max(0) as f64 / seconds) as f32);
                }
                Role::AneTraffic => {
                    let n = unsafe { IOReportStateGetCount(ch) }.max(0);
                    let total: i64 = (0..n).map(|s| unsafe { IOReportStateGetResidency(ch, s) }.max(0)).sum();
                    out.ane_traffic_per_sec = Some((total as f64 / seconds) as f32);
                }
                role => {
                    let count = unsafe { IOReportStateGetCount(ch) }.max(0) as usize;
                    if count != plan.freqs.len() {
                        // 狀態數跟解讀時不同：這次放棄，下次重新解讀
                        self.plans.clear();
                        return None;
                    }
                    let (mut w, mut busy) = (0f64, 0f64);
                    for (s, f) in plan.freqs.iter().enumerate() {
                        let Some(f) = f else { continue };
                        let r = unsafe { IOReportStateGetResidency(ch, s as i32) }.max(0) as f64;
                        w += r * *f as f64;
                        busy += r;
                    }
                    let mhz = if busy > 0.0 { (w / busy) as f32 } else { 0.0 };
                    match role {
                        Role::CoreE(k) => {
                            if let Some(slot) = out.e_core_mhz.get_mut(k) {
                                *slot = mhz;
                            }
                        }
                        Role::CoreP(k) => {
                            if let Some(slot) = out.p_core_mhz.get_mut(k) {
                                *slot = mhz;
                            }
                        }
                        Role::ClusterE => {
                            let e = ec.get_or_insert((0.0, 0.0));
                            e.0 += w;
                            e.1 += busy;
                        }
                        Role::ClusterP => {
                            let p = pc.get_or_insert((0.0, 0.0));
                            p.0 += w;
                            p.1 += busy;
                        }
                        Role::Gpu => out.gpu_mhz = Some(mhz),
                        _ => {}
                    }
                }
            }
        }
        let avg = |c: Option<(f64, f64)>| c.map(|(w, b)| if b > 0.0 { (w / b) as f32 } else { 0.0 });
        out.e_cluster_mhz = avg(ec);
        out.p_cluster_mhz = avg(pc);
        Some(out)
    }

    /// 解讀差值陣列裡每個頻道的角色與狀態對應時脈（只在第一次或頻道數變了時做）。
    fn resolve(&mut self, arr: CFArrayRef, e_cores: usize, p_cores: usize) {
        let mut plans = Vec::new();
        array_for_each(arr, |ch| {
            let c = ch as CFDictionaryRef;
            let (group, subgroup, name, format, unit) = unsafe {
                (
                    cf_to_string(IOReportChannelGetGroup(c)),
                    cf_to_string(IOReportChannelGetSubGroup(c)),
                    cf_to_string(IOReportChannelGetChannelName(c)),
                    IOReportChannelGetFormat(c) & 0xff,
                    cf_to_string(IOReportChannelGetUnitLabel(c)),
                )
            };
            let state_names: Vec<String> = if format == 2 {
                let n = unsafe { IOReportStateGetCount(c) };
                (0..n).map(|i| cf_to_string(unsafe { IOReportStateGetNameForIndex(c, i) })).collect()
            } else {
                Vec::new()
            };
            let role = classify(&group, &subgroup, &name, format, &unit, e_cores, p_cores);
            let freqs = match role {
                Role::CoreE(_) | Role::ClusterE => cpu_state_freqs(&state_names, &self.tables.e),
                Role::CoreP(_) | Role::ClusterP => cpu_state_freqs(&state_names, &self.tables.p),
                Role::Gpu => gpu_state_freqs(&state_names, &self.tables.gpu),
                _ => Vec::new(),
            };
            plans.push(Plan { role, freqs });
        });
        self.plans = plans;
    }
}

/// 狀態名是不是閒置（IDLE、DOWN、OFF）。
fn is_idle(name: &str) -> bool {
    matches!(name.trim(), "IDLE" | "DOWN" | "OFF")
}

/// CPU 的狀態：非閒置的狀態依序對到時脈表第 0、1、2… 檔。
fn cpu_state_freqs(names: &[String], table: &[f32]) -> Vec<Option<f32>> {
    let mut k = 0;
    names
        .iter()
        .map(|n| {
            if is_idle(n) {
                None
            } else {
                let f = table.get(k).copied();
                k += 1;
                Some(f.unwrap_or(0.0))
            }
        })
        .collect()
}

/// GPU 的狀態：第 i 個狀態直接對到時脈表第 i 檔（第 0 個是 OFF、表的第 0 檔是 0）。
fn gpu_state_freqs(names: &[String], table: &[f32]) -> Vec<Option<f32>> {
    names.iter().enumerate().map(|(i, n)| if is_idle(n) { None } else { Some(table.get(i).copied().unwrap_or(0.0)) }).collect()
}

/// 依群組、子群組、頻道名決定角色。
fn classify(group: &str, subgroup: &str, name: &str, format: u32, unit: &str, e_cores: usize, p_cores: usize) -> Role {
    match (group, subgroup) {
        ("CPU Stats", "CPU Core Performance States") if format == 2 => {
            let idx = |prefix: &str| name.strip_prefix(prefix).and_then(|d| d.parse::<usize>().ok());
            if let Some(k) = idx("ECPU").filter(|k| *k < e_cores) {
                Role::CoreE(k)
            } else if let Some(k) = idx("PCPU").filter(|k| *k < p_cores) {
                Role::CoreP(k)
            } else {
                Role::Ignore
            }
        }
        ("CPU Stats", "CPU Complex Performance States") if format == 2 => {
            // ECPU、PCPU（多叢集晶片可能有 PCPU1 之類）；ECPM、PCPM 含義未確認，略過
            let cluster_name = |prefix: &str| name.strip_prefix(prefix).is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()));
            if cluster_name("ECPU") {
                Role::ClusterE
            } else if cluster_name("PCPU") {
                Role::ClusterP
            } else {
                Role::Ignore
            }
        }
        ("GPU Stats", "GPU Performance States") if format == 2 && name == "GPUPH" => Role::Gpu,
        ("Energy Model", _) if format == 1 && name == "GPU Energy" => match unit.trim() {
            "mJ" => Role::GpuEnergy(1e-3),
            "uJ" => Role::GpuEnergy(1e-6),
            "nJ" => Role::GpuEnergy(1e-9),
            _ => Role::Ignore,
        },
        ("Interrupt Statistics (by index)", "ane 0") if format == 1 && name.trim() == "First Level Interrupt Handler Count" => {
            Role::AneIrq
        }
        ("PMP", "AF BW") if format == 2 && name.trim() == "ANE0 RD+WR" => Role::AneTraffic,
        _ => Role::Ignore,
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        unsafe {
            if let Some((p, _)) = self.prev.take() {
                CFRelease(p as CFTypeRef);
            }
            CFRelease(self.channels as CFTypeRef);
            // 訂閱物件本身是 CF 物件（IOReportSubscriptionRef），一起放掉
            CFRelease(self.sub as CFTypeRef);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 裁過的訂閱只回傳要的頻道，而且各角色都解讀得到（M4：4 叢集 + 10 核心 + GPUPH + GPU Energy + ane 0；M5 的 ane 0 換成 PMP ANE0 RD+WR）。
    #[test]
    fn trimmed_subscription_returns_only_wanted_channels() {
        let tables = FreqTables::load();
        let mut r = Reporter::new(tables).expect("IOReport 訂閱失敗");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let reading = r.sample(6, 4).expect("沒有差值");
        let roles: Vec<Role> = r.plans.iter().map(|p| p.role).collect();
        eprintln!("頻道數 {}：{roles:?}", roles.len());
        eprintln!("{reading:?}");
        assert!(roles.len() <= 20, "裁頻道沒有生效：{}", roles.len());
        assert!(roles.contains(&Role::Gpu) && roles.iter().any(|r| matches!(r, Role::GpuEnergy(_))));
        // M4 主訂閱有 ane 0 中斷；M5 沒有，要靠 ane_traffic() 另開的 PMP 訂閱
        assert_eq!(roles.contains(&Role::AneIrq), Reporter::ane_irq_available());
        if !Reporter::ane_irq_available() {
            let mut t = Reporter::ane_traffic().expect("ane 0 與 PMP ANE0 都訂不到");
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(t.sample(0, 0).expect("PMP 沒有差值").ane_traffic_per_sec.is_some());
        }
        assert!(reading.gpu_watts.is_some() && reading.p_cluster_mhz.is_some());
    }

    /// 手動跑：各群組單獨訂閱時 CreateSamples 的耗時。
    #[test]
    #[ignore]
    fn bench_groups() {
        for g in GROUPS {
            let r = Reporter::with_groups(FreqTables::load(), &[g]).unwrap();
            let n = 30;
            let mut acc = 0f64;
            for _ in 0..n {
                std::thread::sleep(std::time::Duration::from_millis(33));
                let t = Instant::now();
                let s1 = unsafe { IOReportCreateSamples(r.sub, r.channels, std::ptr::null()) };
                acc += t.elapsed().as_secs_f64();
                unsafe { CFRelease(s1 as CFTypeRef) };
            }
            eprintln!("{g:?}: {:.3} ms", acc / n as f64 * 1e3);
        }
    }

    /// 手動跑：幾種群組組合的 CreateSamples 耗時。
    #[test]
    #[ignore]
    fn bench_combos() {
        let combos: Vec<Vec<usize>> = vec![vec![1], vec![0, 1], vec![1, 2, 3, 4], vec![0, 1, 2, 3, 4], vec![2, 3], vec![2, 3, 4]];
        for c in combos {
            let gs: Vec<_> = c.iter().map(|&i| GROUPS[i]).collect();
            let r = Reporter::with_groups(FreqTables::load(), &gs).unwrap();
            let n = 40;
            let mut acc = 0f64;
            for _ in 0..n {
                std::thread::sleep(std::time::Duration::from_millis(33));
                let t = Instant::now();
                let s1 = unsafe { IOReportCreateSamples(r.sub, r.channels, std::ptr::null()) };
                acc += t.elapsed().as_secs_f64();
                unsafe { CFRelease(s1 as CFTypeRef) };
            }
            eprintln!("{c:?}: {:.3} ms", acc / n as f64 * 1e3);
        }
    }

    /// 手動跑：各步驟耗時。
    #[test]
    #[ignore]
    fn bench_steps() {
        let mut r = Reporter::new(FreqTables::load()).unwrap();
        let _ = r.sample(6, 4);
        let (mut a, mut b, mut c) = (0f64, 0f64, 0f64);
        let n = 50;
        for _ in 0..n {
            std::thread::sleep(std::time::Duration::from_millis(33));
            let t = Instant::now();
            let s1 = unsafe { IOReportCreateSamples(r.sub, r.channels, std::ptr::null()) };
            a += t.elapsed().as_secs_f64();
            let (p, _) = r.prev.take().unwrap();
            let t = Instant::now();
            let d = unsafe { IOReportCreateSamplesDelta(p, s1, std::ptr::null()) };
            b += t.elapsed().as_secs_f64();
            unsafe { CFRelease(d as CFTypeRef); CFRelease(p as CFTypeRef); }
            r.prev = Some((s1, Instant::now()));
            let t = Instant::now();
            let _ = r.sample(6, 4);
            c += t.elapsed().as_secs_f64();
        }
        eprintln!("CreateSamples {:.3} ms、Delta {:.3} ms、整個 sample {:.3} ms", a / n as f64 * 1e3, b / n as f64 * 1e3, c / n as f64 * 1e3);
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 做法照 macmon：CopyChannelsInGroup → MergeChannels → MutableCopy → CreateSubscription，取樣用自己那份頻道表
//   （不是 subbed 回傳的那份）。訂閱前把 IOReportChannels 陣列換成只含要的頻道，實測取樣只回傳裁過的頻道。
// 2026-12-10 M4 時脈表：E = voltage-states1-sram（kHz，8 檔 900～2892）、P = voltage-states5-sram（kHz，20 檔 912～4464）、
//   GPU = voltage-states9（Hz，16 檔，第 0 檔是 0）。CPU 狀態名 VxPy 依序對到非閒置檔位；GPUPH 第 i 個狀態對到表第 i 檔。
//   別的晶片表號可能不同，換機要用 probe 的 vt 指令重驗。
// 2026-12-10 Energy Model 的 CPU/ANE/DRAM（mJ）在 macOS 27.2.1 凍結不動，只有 GPU Energy（nJ）會動；CPU 功耗改由 SMC PHPC。
// 2026-12-10 ANE 頻道名前面有一串空白，比對一律 trim。
// 2026-12-10 成本（取樣間隔 33 ms 時實測）：IOReportCreateSamples 約 3 ms，其中 CPU Core Performance States 單獨就約 2 ms，
//   Complex 再加 0.1 ms，GPU+Energy+ANE 約加 0.9 ms；Delta 約 0.3 ms。跟群組裡頻道多寡無關、是每個提供者的固定成本，
//   所以 engine.rs 把 IOReport 讀取限制在約每 0.1 秒一次。量測用 cargo test --release -p osview-core bench_ -- --ignored --nocapture。
// #endregion
