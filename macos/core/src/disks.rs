//! 實體磁碟：列舉 IOBlockStorageDriver，每次取樣讀它的 Statistics 累計值，跟上一次相減算出讀寫速率、使用中時間與回應時間。

use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::time::{Duration, Instant};

use core_foundation::string::CFString;
use core_foundation_sys::dictionary::CFDictionaryRef;

use crate::ffi::*;
use osview_model::DiskSample;

/// 磁碟清單多久重新整理一次（插拔外接碟、各磁碟已使用與可用量）。
const REFRESH: Duration = Duration::from_secs(10);

/// Statistics 裡用得到的累計值。
#[derive(Clone, Copy, Default)]
struct Stats {
    read_bytes: u64,
    write_bytes: u64,
    read_ops: u64,
    write_ops: u64,
    read_ns: u64,
    write_ns: u64,
}

struct Disk {
    driver: IoObject,
    id: u64,
    index: u32,
    model: String,
    capacity: u64,
    internal: bool,
    prev: Option<(Stats, Instant)>,
    last: Option<(f64, f64, f32, f64)>,
}

/// 每次取樣都要查的字典鍵，先建好免得每次建 CFString。
struct Keys {
    statistics: CFString,
    read_bytes: CFString,
    write_bytes: CFString,
    read_ops: CFString,
    write_ops: CFString,
    read_ns: CFString,
    write_ns: CFString,
}

/// 【職責】追蹤實體磁碟清單與各自上一次的累計值，產生每次取樣的 DiskSample。
/// 【生命週期】Engine 持有一個；第一次 sample 時列舉磁碟，之後每 10 秒重新列舉一次（保留同一顆磁碟的上一次累計值），
///   同時重算各磁碟上已掛載磁區的已使用與可用量。
/// 【執行緒】只在取樣執行緒上用。
pub(crate) struct DiskTracker {
    disks: Vec<Disk>,
    refreshed: Option<Instant>,
    /// 實體磁碟（driver 的 IORegistry 編號）→ 已掛載磁區合計的（已使用, 可用）位元組。
    usage: HashMap<u64, (u64, u64)>,
    keys: Keys,
}

// SAFETY：裡面的 CFString 是不可變的鍵、IoObject 是 Mach port；整個追蹤器同一時間只由一條執行緒使用（見【執行緒】）。
unsafe impl Send for DiskTracker {}

impl DiskTracker {
    /// 建立空的追蹤器；第一次 sample 才列舉磁碟。
    pub fn new() -> DiskTracker {
        let k = CFString::new;
        DiskTracker {
            disks: Vec::new(),
            refreshed: None,
            usage: HashMap::new(),
            keys: Keys {
                statistics: k("Statistics"),
                read_bytes: k("Bytes (Read)"),
                write_bytes: k("Bytes (Write)"),
                read_ops: k("Operations (Read)"),
                write_ops: k("Operations (Write)"),
                read_ns: k("Total Time (Read)"),
                write_ns: k("Total Time (Write)"),
            },
        }
    }

    /// 【行為】讀每顆實體磁碟的累計值，跟上一次相減，回傳依編號排序的 DiskSample。
    ///   某顆磁碟第一次出現時沒有上一次可比，速率給 0；兩次之間間隔是 0 時沿用上次的速率。
    ///   ssd_temp 是感測器執行緒最近讀到的 SSD 溫度，只填給內建磁碟。
    pub fn sample(&mut self, ssd_temp: Option<f32>) -> Vec<DiskSample> {
        if self.refreshed.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.refresh();
        }
        let now = Instant::now();
        let mut out = Vec::with_capacity(self.disks.len());
        for d in &mut self.disks {
            let cur = read_stats(&d.driver, &self.keys);
            let (read_bps, write_bps, active, resp) = match (cur, d.prev) {
                (Some(c), Some((p, t0))) => {
                    let secs = now.duration_since(t0).as_secs_f64();
                    if secs <= 0.0 {
                        d.last.unwrap_or_default()
                    } else {
                        let busy_ns = c.read_ns.saturating_sub(p.read_ns) + c.write_ns.saturating_sub(p.write_ns);
                        let ops = c.read_ops.saturating_sub(p.read_ops) + c.write_ops.saturating_sub(p.write_ops);
                        let r = (
                            c.read_bytes.saturating_sub(p.read_bytes) as f64 / secs,
                            c.write_bytes.saturating_sub(p.write_bytes) as f64 / secs,
                            (busy_ns as f64 / (secs * 1e9) * 100.0).min(100.0) as f32,
                            if ops > 0 { busy_ns as f64 / ops as f64 / 1e6 } else { 0.0 },
                        );
                        d.last = Some(r);
                        r
                    }
                }
                _ => (0.0, 0.0, 0.0, 0.0),
            };
            if let Some(c) = cur {
                d.prev = Some((c, now));
            }
            out.push(DiskSample {
                index: d.index,
                model: d.model.clone(),
                active,
                avg_response_ms: resp,
                read_bps,
                write_bps,
                capacity: d.capacity,
                volume_used: self.usage.get(&d.id).map(|v| v.0),
                volume_free: self.usage.get(&d.id).map(|v| v.1),
                internal: d.internal,
                temp: if d.internal { ssd_temp } else { None },
                smart: None, // engine 用感測器執行緒讀的 SMART 補上（只補內建磁碟）
            });
        }
        out
    }

    /// 重新列舉實體磁碟；已知的磁碟（同一個 IORegistry 編號）保留上一次的累計值。順便重算各磁碟的已使用與可用量。
    fn refresh(&mut self) {
        self.refreshed = Some(Instant::now());
        self.usage = mounted_usage();
        let mut old: Vec<Disk> = std::mem::take(&mut self.disks);
        let mut fresh = Vec::new();
        for driver in services("IOBlockStorageDriver") {
            let id = driver.registry_id();
            if let Some(pos) = old.iter().position(|d| d.id == id) {
                fresh.push(old.swap_remove(pos));
                continue;
            }
            if let Some(d) = describe(driver, id) {
                fresh.push(d);
            }
        }
        fresh.sort_by_key(|d| d.index);
        self.disks = fresh;
    }
}

/// 讀一顆磁碟的描述；磁碟映像、容量 0、找不到 IOMedia 的回 None。
fn describe(driver: IoObject, id: u64) -> Option<Disk> {
    let media = driver.children(c"IOService").into_iter().find(|c| c.conforms_to(c"IOMedia"))?;
    let (mut index, mut capacity) = (None, 0u64);
    media.with_properties(|p| {
        index = cf_i64(dict_get(p, "BSD Unit")).map(|u| u as u32);
        capacity = cf_i64(dict_get(p, "Size")).unwrap_or(0).max(0) as u64;
    });
    let index = index?;
    if capacity == 0 {
        return None;
    }
    let proto = driver.search_parents("Protocol Characteristics");
    let interconnect = cf_string(dict_get(proto.get() as CFDictionaryRef, "Physical Interconnect")).unwrap_or_default();
    if !is_dict(proto.get()) || interconnect == "Virtual Interface" {
        return None;
    }
    let location = cf_string(dict_get(proto.get() as CFDictionaryRef, "Physical Interconnect Location")).unwrap_or_default();
    let chars = driver.search_parents("Device Characteristics");
    let model = if is_dict(chars.get()) {
        let d = chars.get() as CFDictionaryRef;
        let vendor = cf_string(dict_get(d, "Vendor Name")).unwrap_or_default();
        let product = cf_string(dict_get(d, "Product Name")).unwrap_or_default();
        let (vendor, product) = (vendor.trim(), product.trim());
        if vendor.is_empty() || product.starts_with(vendor) { product.to_string() } else { format!("{vendor} {product}") }
    } else {
        String::new()
    };
    Some(Disk { driver, id, index, model, capacity, internal: location == "Internal", prev: None, last: None })
}

fn read_stats(driver: &IoObject, k: &Keys) -> Option<Stats> {
    let s = driver.property(&k.statistics);
    if !is_dict(s.get()) {
        return None;
    }
    let d = s.get() as CFDictionaryRef;
    let n = |key: &CFString| cf_i64(dict_get_cf(d, key)).unwrap_or(0).max(0) as u64;
    Some(Stats {
        read_bytes: n(&k.read_bytes),
        write_bytes: n(&k.write_bytes),
        read_ops: n(&k.read_ops),
        write_ops: n(&k.write_ops),
        read_ns: n(&k.read_ns),
        write_ns: n(&k.write_ns),
    })
}

/// 所有已掛載的磁區，依所在的實體磁碟（IOBlockStorageDriver 的 IORegistry 編號）加總成（已使用, 可用）位元組。
/// 掛載來源不是 /dev/diskN 的（網路磁碟、Time Machine 快照）不算。同一個 APFS 容器裡的磁區只算一次：
/// APFS 的 statfs 裡 f_blocks 是整個容器、f_bavail 是容器剩餘，所以已使用 = f_blocks − f_bavail
/// （等於 diskutil 的 Capacity In Use By Volumes）；其他格式每個磁區各自這樣算再加總。
fn mounted_usage() -> HashMap<u64, (u64, u64)> {
    let mut out: HashMap<u64, (u64, u64)> = HashMap::new();
    let mut seen = HashSet::new();
    for fs in mounts() {
        let dev = unsafe { CStr::from_ptr(fs.f_mntfromname.as_ptr()) }.to_string_lossy().into_owned();
        let Some(bsd) = dev.strip_prefix("/dev/") else { continue };
        let Some(media) = media_for_bsd_name(bsd) else { continue };
        // 往上走：記下第一個 APFS 容器，走到實體磁碟的 driver 為止
        let media_id = media.registry_id();
        let (mut container, mut driver) = (None, None);
        let mut cur = Some(media);
        for _ in 0..64 {
            let Some(node) = cur else { break };
            if container.is_none() && node.conforms_to(c"AppleAPFSContainer") {
                container = Some(node.registry_id());
            }
            if node.conforms_to(c"IOBlockStorageDriver") {
                driver = Some(node.registry_id());
                break;
            }
            cur = node.parent();
        }
        let Some(driver) = driver else { continue };
        if !seen.insert((driver, container.unwrap_or(media_id))) {
            continue;
        }
        let bs = fs.f_bsize as u64;
        let e = out.entry(driver).or_default();
        e.0 += fs.f_blocks.saturating_sub(fs.f_bavail) * bs;
        e.1 += fs.f_bavail * bs;
    }
    out
}

/// 【行為】某個路徑（例如 Time Machine 的掛載點）所在的實體磁碟編號（BSD Unit，例如外接碟是 6）：
///   statfs 找到掛載來源，沿 IORegistry 往上走到實體磁碟的 driver，再讀它底下 IOMedia 的 BSD Unit。
///   路徑不存在、不是本機磁碟（網路磁碟）時 None。
pub(crate) fn physical_disk_of(path: &str) -> Option<u32> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut fs) } != 0 {
        return None;
    }
    let dev = unsafe { CStr::from_ptr(fs.f_mntfromname.as_ptr()) }.to_string_lossy().into_owned();
    let mut cur = media_for_bsd_name(dev.strip_prefix("/dev/")?)?;
    for _ in 0..64 {
        if cur.conforms_to(c"IOBlockStorageDriver") {
            let media = cur.children(c"IOService").into_iter().find(|m| m.conforms_to(c"IOMedia"))?;
            let mut unit = None;
            media.with_properties(|p| unit = cf_i64(dict_get(p, "BSD Unit")).map(|u| u as u32));
            return unit;
        }
        cur = cur.parent()?;
    }
    None
}

/// getfsstat 列出的所有掛載點（不等待網路磁碟回應）。
fn mounts() -> Vec<libc::statfs> {
    let n = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if n <= 0 {
        return Vec::new();
    }
    // 多留幾格，兩次呼叫之間剛好有新的掛載也放得下
    let mut buf: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; n as usize + 8];
    let size = (buf.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    let n = unsafe { libc::getfsstat(buf.as_mut_ptr(), size, libc::MNT_NOWAIT) };
    buf.truncate(n.max(0) as usize);
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 開機磁碟一定有掛載的磁區：至少有一顆磁碟的已使用量大於 0。
    #[test]
    fn mounted_usage_covers_the_boot_disk() {
        let t = Instant::now();
        let usage = mounted_usage();
        eprintln!("mounted_usage：{} 顆磁碟，{:?}", usage.len(), t.elapsed());
        assert!(usage.values().any(|(used, _)| *used > 0));
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 「/」在 disk3s1s1（APFS 合成磁碟），實體 driver 的 BSD Unit 是 0，直接比編號永遠對不上；
//   要從 IOMedia 沿 IOService 父節點走到 IOBlockStorageDriver（disk3s1s1 → … → AppleAPFSContainer → disk0s2 → disk0 → driver）。
// 2026-12-10 APFS 的 df Used 只是該磁區自己的用量；容器用量要 f_blocks − f_bavail，實測與 diskutil apfs list 一致（262.7 GB）。
// 2026-12-14 原本只算開機磁碟，外接碟一直顯示「—」。改成 getfsstat 掃全部掛載點、依實體磁碟加總、同一 APFS 容器只算一次。
//   M4 Mac mini 外接 Kingston（容器 disk7，SSD＋TimeMachine 兩個磁區，另有十幾個 Time Machine 快照掛載）：
//   705.8／294.2 GB，跟 diskutil 的 Capacity In Use／Not Allocated 一模一樣。整段 2～6 毫秒，在取樣執行緒上每 10 秒一次。
// 2026-12-10 USB 外接碟的 Device Characteristics 掛在 IOBlockStorageServices，NVMe 內建碟掛在 IOEmbeddedNVMeBlockDevice，
//   所以用 IORegistryEntrySearchCFProperty 往父節點找，不寫死層數。磁碟映像的 Physical Interconnect 是 "Virtual Interface"。
// #endregion
