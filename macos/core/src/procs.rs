//! 各 App 的資源用量：列出所有行程，讀 proc_pid_rusage（rusage_info_v6）的 CPU 時間、CPU 能耗、記憶體與磁碟讀寫，
//! 跟上一次算差值，依 App 合併（同一個 .app 底下的 Helper 算在一起）。只讀得到自己的行程；root 與其他使用者的
//! 行程（WindowServer、kernel_task 等）回 EPERM，它們的 CPU 用量用「整機 CPU − 讀得到的合計」估。
//! GPU 另外從 IOAccelerator 底下各用戶端的 AppUsage（accumulatedGPUTime，奈秒）算，root 行程也讀得到。
//! 網路收送由 netproc 在背景用 nettop 量（約每 5 秒一份）；root 行程也量得到，跟 GPU 一樣另開 cpu_known = false 的一筆。

use std::collections::HashMap;
use std::time::Instant;

use core_foundation::string::CFString;
use core_foundation_sys::array::{CFArrayGetTypeID, CFArrayRef};
use core_foundation_sys::base::CFGetTypeID;
use core_foundation_sys::dictionary::CFDictionaryRef;

use crate::ffi::*;
use crate::netproc::NetProcReader;
use crate::sys;
use osview_model::{AppUsage, AppsSample};

/// 畫面最多列幾個 App（依 CPU 能耗與記憶體各取前段，合併後不超過這個數）。
const KEEP: usize = 30;
/// host_processor_info 的 tick 頻率（次/秒）。
const TICKS_PER_SEC: f64 = 100.0;

/// rusage_info_v6（sys/resource.h）：16 位元組 UUID 加 56 個 uint64，共 464 位元組。只用到下面幾個欄位的索引。
#[repr(C)]
struct RusageV6 {
    _uuid: [u8; 16],
    v: [u64; 56],
}
const _: () = assert!(std::mem::size_of::<RusageV6>() == 464);
const RI_USER_TIME: usize = 0;
const RI_SYSTEM_TIME: usize = 1;
const RI_PHYS_FOOTPRINT: usize = 7;
const RI_PROC_START_ABSTIME: usize = 8;
const RI_DISKIO_BYTESREAD: usize = 16;
const RI_DISKIO_BYTESWRITTEN: usize = 17;
const RI_ENERGY_NJ: usize = 40;
const RUSAGE_INFO_V6: libc::c_int = 6;

/// 一個行程上一次讀到的累計值。
#[derive(Clone, Copy)]
struct Prev {
    start: u64,
    cpu: u64,
    energy: u64,
    read: u64,
    write: u64,
}

/// 【職責】追蹤所有讀得到的行程，每次 sample 算出這段時間各 App 的 CPU、CPU 能耗、記憶體、磁碟讀寫與網路收送。
/// 【生命週期】感測器執行緒建一個；建立時順便開網路量測的背景執行緒。第一次 sample 只建基準、回 None。
/// 【執行緒】只在感測器執行緒（或 --dump 的呼叫端）上用，外層有 Mutex。
pub(crate) struct ProcTracker {
    prev: HashMap<i32, Prev>,
    /// （pid, 啟動時刻）→ App 名稱；pid 被重用時啟動時刻不同，會重新查。
    names: HashMap<(i32, u64), String>,
    prev_ticks: Vec<[u64; 4]>,
    /// 上一次各 pid 的 GPU 時間合計（奈秒）。
    prev_gpu: HashMap<i32, u64>,
    last: Option<Instant>,
    /// mach 時間單位換奈秒的比例（numer / denom）。
    ns_per_tick: f64,
    /// 各行程網路收送（背景執行緒量）。
    net: NetProcReader,
}

impl ProcTracker {
    /// 建立空的追蹤器，並開始在背景量各行程的網路收送。
    // mach_timebase_info 在 libc 標成 deprecated（建議 mach2 crate），sys.rs 的 mach 呼叫也是這樣處理
    #[allow(deprecated)]
    pub fn new() -> ProcTracker {
        let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
        unsafe { libc::mach_timebase_info(&mut tb) };
        let ns_per_tick = if tb.denom == 0 { 1.0 } else { tb.numer as f64 / tb.denom as f64 };
        ProcTracker { prev: HashMap::new(), names: HashMap::new(), prev_ticks: Vec::new(), prev_gpu: HashMap::new(), last: None, ns_per_tick, net: NetProcReader::start() }
    }

    /// 【行為】讀一次所有行程，回傳跟上一次之間各 App 的用量（App 依 CPU 能耗由高到低，最多 KEEP 個）。
    ///   網路收送是背景量到的最近一份（約每 5 秒更新），不是這一秒的。
    ///   第一次呼叫（沒有基準）回 None。約 2～3 毫秒（900 多個行程）。
    pub fn sample(&mut self) -> Option<AppsSample> {
        let now = Instant::now();
        let ticks = sys::cpu_ticks();
        let pids = list_pids();
        let mut next: HashMap<i32, Prev> = HashMap::with_capacity(pids.len());
        let mut apps: HashMap<String, AppUsage> = HashMap::new();
        let elapsed = self.last.map(|t| now.duration_since(t).as_secs_f64()).filter(|s| *s > 0.0);
        let mut readable = 0u32;
        let mut readable_cpu_ns = 0f64;
        let mut energy_total = 0f64;
        for &pid in &pids {
            let Some(r) = rusage(pid) else { continue };
            readable += 1;
            let cur = Prev {
                start: r.v[RI_PROC_START_ABSTIME],
                cpu: r.v[RI_USER_TIME] + r.v[RI_SYSTEM_TIME],
                energy: r.v[RI_ENERGY_NJ],
                read: r.v[RI_DISKIO_BYTESREAD],
                write: r.v[RI_DISKIO_BYTESWRITTEN],
            };
            next.insert(pid, cur);
            let Some(secs) = elapsed else { continue };
            let name = self.names.entry((pid, cur.start)).or_insert_with(|| app_name(pid)).clone();
            let app = apps.entry(name.clone()).or_insert_with(|| AppUsage {
                name,
                processes: 0,
                cpu_known: true,
                cpu_percent: 0.0,
                gpu_percent: 0.0,
                energy_w: 0.0,
                memory: 0,
                disk_read_bps: 0.0,
                disk_write_bps: 0.0,
                net_in_bps: 0.0,
                net_out_bps: 0.0,
            });
            app.processes += 1;
            app.memory += r.v[RI_PHYS_FOOTPRINT];
            // 上一次沒看過、或 pid 被重用（啟動時刻不同）的行程，這次只當基準、不算差值
            let Some(p) = self.prev.get(&pid).filter(|p| p.start == cur.start) else { continue };
            let cpu_ns = cur.cpu.saturating_sub(p.cpu) as f64 * self.ns_per_tick;
            let energy_j = cur.energy.saturating_sub(p.energy) as f64 / 1e9;
            readable_cpu_ns += cpu_ns;
            energy_total += energy_j / secs;
            app.cpu_percent += (cpu_ns / 1e9 / secs * 100.0) as f32;
            app.energy_w += (energy_j / secs) as f32;
            app.disk_read_bps += cur.read.saturating_sub(p.read) as f64 / secs;
            app.disk_write_bps += cur.write.saturating_sub(p.write) as f64 / secs;
        }
        // GPU：各 pid 的累計 GPU 時間跟上次比；用戶端關掉時累計會變小，那一段當 0
        let gpu_now = gpu_time_by_pid();
        if let Some(secs) = elapsed {
            for (&pid, (ns, creator)) in &gpu_now {
                let delta = ns.saturating_sub(self.prev_gpu.get(&pid).copied().unwrap_or(*ns));
                // 讀不到 rusage 的行程這段沒用 GPU 就不列（系統背景程式很多都有 GPU 用戶端）
                if delta == 0 && !next.contains_key(&pid) {
                    continue;
                }
                let start = next.get(&pid).map_or(0, |p| p.start);
                let name = self
                    .names
                    .entry((pid, start))
                    .or_insert_with(|| {
                        let n = app_name(pid);
                        if n.starts_with("pid ") { creator.clone() } else { n }
                    })
                    .clone();
                let readable = next.contains_key(&pid);
                let app = apps.entry(name.clone()).or_insert_with(|| AppUsage {
                    name,
                    processes: 0,
                    cpu_known: false,
                    cpu_percent: 0.0,
                    gpu_percent: 0.0,
                    energy_w: 0.0,
                    memory: 0,
                    disk_read_bps: 0.0,
                    disk_write_bps: 0.0,
                    net_in_bps: 0.0,
                    net_out_bps: 0.0,
                });
                if !readable && !app.cpu_known {
                    app.processes += 1;
                }
                app.gpu_percent += (delta as f64 / 1e9 / secs * 100.0) as f32;
            }
        }
        self.prev_gpu = gpu_now.into_iter().map(|(pid, (ns, _))| (pid, ns)).collect();
        // 網路：自己的行程加到它的 App；讀不到 rusage 的系統行程跟 GPU 一樣另開一筆（cpu_known = false），
        //   表格不列，畫面下方的「網路用最多（含系統行程）」會用到
        let mut net_pids: Vec<i32> = Vec::new();
        if elapsed.is_some() {
            let (rates, net_names) = self.net.rates();
            net_pids = rates.keys().copied().collect();
            for (pid, (rx, tx)) in rates {
                let start = next.get(&pid).map_or(0, |p| p.start);
                let name = self
                    .names
                    .entry((pid, start))
                    .or_insert_with(|| {
                        let n = app_name(pid);
                        if n.starts_with("pid ") { net_names.get(&pid).cloned().unwrap_or(n) } else { n }
                    })
                    .clone();
                let readable = next.contains_key(&pid);
                let app = apps.entry(name.clone()).or_insert_with(|| AppUsage {
                    name,
                    processes: 0,
                    cpu_known: false,
                    cpu_percent: 0.0,
                    gpu_percent: 0.0,
                    energy_w: 0.0,
                    memory: 0,
                    disk_read_bps: 0.0,
                    disk_write_bps: 0.0,
                    net_in_bps: 0.0,
                    net_out_bps: 0.0,
                });
                if !readable && !app.cpu_known {
                    app.processes += 1;
                }
                app.net_in_bps += rx;
                app.net_out_bps += tx;
            }
        }

        let prev_ticks = std::mem::replace(&mut self.prev_ticks, ticks);
        self.prev = next;
        self.last = Some(now);
        // 結束的行程不再查名稱（讀不到 rusage、只有 GPU 或網路的行程用啟動時刻 0 當鍵）
        let gpu = &self.prev_gpu;
        self.names.retain(|(pid, start), _| {
            self.prev.get(pid).is_some_and(|p| p.start == *start) || (*start == 0 && (gpu.contains_key(pid) || net_pids.contains(pid)))
        });
        let secs = elapsed?;

        // 整機忙碌的核心秒數（tick 是 1/100 秒）減掉讀得到的合計，就是讀不到的行程用掉的
        let busy_ticks: u64 = self
            .prev_ticks
            .iter()
            .zip(&prev_ticks)
            .map(|(c, p)| {
                let d = |i: usize| c[i].saturating_sub(p[i]);
                d(0) + d(1) + d(3)
            })
            .sum();
        let others = (prev_ticks.len() == self.prev_ticks.len() && !prev_ticks.is_empty()).then(|| {
            let host_s = busy_ticks as f64 / TICKS_PER_SEC;
            ((host_s - readable_cpu_ns / 1e9).max(0.0) / secs * 100.0) as f32
        });

        let mut list: Vec<AppUsage> = apps.into_values().collect();
        list.sort_by(|a, b| b.energy_w.total_cmp(&a.energy_w).then(b.cpu_percent.total_cmp(&a.cpu_percent)));
        // 能耗前段之外，記憶體、GPU、網路用最多的也留著（畫面的「記憶體用最多」「GPU 用最多」要用，網路大的 App 不該被擠掉）
        let mut by_mem: Vec<&AppUsage> = list.iter().collect();
        by_mem.sort_by(|a, b| b.memory.cmp(&a.memory));
        let mut extra: Vec<String> = by_mem.iter().take(KEEP / 4).map(|a| a.name.clone()).collect();
        let mut by_gpu: Vec<&AppUsage> = list.iter().filter(|a| a.gpu_percent > 0.0).collect();
        by_gpu.sort_by(|a, b| b.gpu_percent.total_cmp(&a.gpu_percent));
        extra.extend(by_gpu.iter().take(KEEP / 4).map(|a| a.name.clone()));
        let mut by_net: Vec<&AppUsage> = list.iter().filter(|a| a.net_in_bps + a.net_out_bps > 0.0).collect();
        by_net.sort_by(|a, b| (b.net_in_bps + b.net_out_bps).total_cmp(&(a.net_in_bps + a.net_out_bps)));
        extra.extend(by_net.iter().take(KEEP / 4).map(|a| a.name.clone()));
        let mut kept: Vec<AppUsage> = Vec::new();
        for a in list {
            if kept.len() < KEEP / 2 || extra.contains(&a.name) {
                kept.push(a);
            }
        }
        Some(AppsSample {
            apps: kept,
            readable,
            total: pids.len() as u32,
            others_cpu_percent: others,
            energy_total_w: energy_total as f32,
        })
    }
}

/// 【行為】IOAccelerator 底下各用戶端（例如 AGXDeviceUserClient，未註冊所以要從 GPU 節點往下走）的 GPU 時間，
///   依 pid 加總：pid → （accumulatedGPUTime 合計，奈秒；IOUserClientCreator 裡的行程名稱，最多 16 字）。
fn gpu_time_by_pid() -> HashMap<i32, (u64, String)> {
    let creator_key = CFString::new("IOUserClientCreator");
    let usage_key = CFString::new("AppUsage");
    let mut out: HashMap<i32, (u64, String)> = HashMap::new();
    for accel in services("IOAccelerator") {
        for client in accel.children(c"IOService") {
            let usage = client.property(&usage_key);
            let u = usage.get();
            if u.is_null() || unsafe { CFGetTypeID(u) != CFArrayGetTypeID() } {
                continue;
            }
            let Some((pid, name)) = cf_string(client.property(&creator_key).get()).as_deref().and_then(parse_creator) else { continue };
            let mut ns = 0u64;
            array_for_each(u as CFArrayRef, |d| {
                if is_dict(d) {
                    ns += cf_i64(dict_get(d as CFDictionaryRef, "accumulatedGPUTime")).unwrap_or(0).max(0) as u64;
                }
            });
            let e = out.entry(pid).or_insert((0, name));
            e.0 += ns;
        }
    }
    out
}

/// 「pid 418, WindowServer」拆成（418, "WindowServer"）。
fn parse_creator(s: &str) -> Option<(i32, String)> {
    let (pid, name) = s.strip_prefix("pid ")?.split_once(',')?;
    Some((pid.trim().parse().ok()?, name.trim().to_string()))
}

/// 所有行程的 pid（不含 0）。
fn list_pids() -> Vec<i32> {
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0i32; n as usize + 64];
    let bytes = (buf.len() * std::mem::size_of::<i32>()) as libc::c_int;
    let n = unsafe { libc::proc_listallpids(buf.as_mut_ptr() as *mut libc::c_void, bytes) };
    buf.truncate(n.max(0) as usize);
    buf.retain(|p| *p > 0);
    buf
}

/// 讀一個行程的 rusage_info_v6；沒權限（EPERM）或行程已結束時 None。
fn rusage(pid: i32) -> Option<RusageV6> {
    let mut r = RusageV6 { _uuid: [0; 16], v: [0; 56] };
    let rc = unsafe { libc::proc_pid_rusage(pid, RUSAGE_INFO_V6, &mut r as *mut RusageV6 as *mut libc::rusage_info_t) };
    (rc == 0).then_some(r)
}

/// 【行為】行程所屬的 App 名稱：執行檔路徑裡最外層的「X.app」取 X（所以 Code Helper 會算在 Visual Studio Code 底下）；
///   不在 .app 裡、而且執行檔名稱只是版本號的（例如 …/claude/versions/2.1.346），用上層的資料夾名稱（claude）；
///   其他用行程名稱。都讀不到時回「pid N」。
pub(crate) fn app_name(pid: i32) -> String {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    if n > 0 {
        let path = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
        if let Some(name) = outermost_app(&path).or_else(|| versioned_tool(&path)) {
            return name;
        }
    }
    let mut nb = [0u8; 256];
    let n = unsafe { libc::proc_name(pid, nb.as_mut_ptr() as *mut libc::c_void, nb.len() as u32) };
    if n > 0 {
        return String::from_utf8_lossy(&nb[..n as usize]).into_owned();
    }
    format!("pid {pid}")
}

/// 「/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/…」取出「Visual Studio Code」；沒有 .app 時 None。
fn outermost_app(path: &str) -> Option<String> {
    path.split('/').find_map(|c| c.strip_suffix(".app")).filter(|n| !n.is_empty()).map(str::to_string)
}

/// 執行檔名稱只是版本號（只有數字和點，例如 2.1.346）時，往上找第一個不是版本號、也不是 versions 的資料夾名稱；
/// 「…/claude/versions/2.1.346」取出「claude」。檔名不是版本號時 None。
fn versioned_tool(path: &str) -> Option<String> {
    let is_version = |s: &str| !s.is_empty() && s.contains('.') && s.chars().all(|c| c.is_ascii_digit() || c == '.');
    let mut parts = path.split('/').rev().filter(|c| !c.is_empty());
    if !is_version(parts.next()?) {
        return None;
    }
    parts.find(|c| !is_version(c) && !c.eq_ignore_ascii_case("versions")).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_helpers_under_outermost_app() {
        assert_eq!(
            outermost_app("/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Renderer).app/Contents/MacOS/Code Helper (Renderer)"),
            Some("Visual Studio Code".into())
        );
        assert_eq!(outermost_app("/usr/libexec/rapportd"), None);
    }

    #[test]
    fn names_version_numbered_executables_by_folder() {
        assert_eq!(versioned_tool("/Users/x/.local/share/claude/versions/2.1.346"), Some("claude".into()));
        assert_eq!(versioned_tool("/opt/tool/1.2/1.2.3"), Some("tool".into()));
        assert_eq!(versioned_tool("/usr/libexec/rapportd"), None);
        assert_eq!(versioned_tool("/usr/bin/python3"), None);
    }

    #[test]
    fn parses_gpu_client_creator() {
        assert_eq!(parse_creator("pid 418, WindowServer"), Some((418, "WindowServer".into())));
        assert_eq!(parse_creator("pid 696, com.apple.dock.e"), Some((696, "com.apple.dock.e".into())));
        assert_eq!(parse_creator("WindowServer"), None);
    }

    /// 自己這個測試行程一定讀得到；第二次 sample 有結果，讀得到的數量不超過總數。
    #[test]
    fn samples_own_processes() {
        let mut t = ProcTracker::new();
        assert!(t.sample().is_none());
        std::thread::sleep(std::time::Duration::from_millis(300));
        let s = t.sample().expect("第二次應該有結果");
        assert!(s.readable > 0 && s.readable <= s.total && !s.apps.is_empty());
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 M5（Mac17,3）實測：939 個行程讀得到 614 個，其餘 EPERM（root 與系統行程，例如 WindowServer、bluetoothd）。
//   掃一輪 rusage 約 1.3 毫秒、proc_pidpath 約 1.5 毫秒（所以路徑按 pid＋啟動時刻快取）。
// 2026-12-13 ri_energy_nj 只算 CPU（不含 GPU、螢幕）：效能核心跑滿一顆 2.84 W，背景優先權跑滿一顆節能核心 0.05 W；
//   讀得到的行程合計常只有零點幾瓦，整機卻 7～8 W，正常。ri_*_time 是 mach 時間單位（這台 125/3），要換算。
// 2026-12-13 GPU：AGXDeviceUserClient（AGXAcceleratorG17G 的子節點，!registered）的 AppUsage 陣列有 accumulatedGPUTime，
//   單位是奈秒（各用戶端增量合計／秒數 ≈ PerformanceStatistics 的 Device Utilization：閒置 5.6% vs 5.0%、Metal 滿載 101% vs 95%）。
//   root 行程（WindowServer）也有。ioreg 文字輸出的屬性順序不固定，別用「上一行的 IOUserClientCreator」配對。
// #endregion
