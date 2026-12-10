//! 靜態資訊的實際取得：記憶體總量、DXGI 介面卡、背景的 WMI 細節（記憶體、磁碟、驅動程式、NPU 名稱）。
//! 資料型別 StaticInfo 等定義在 snapshot.rs，這裡補它們的建構與載入。對應 C# 版 Sampling/StaticInfo.cs。

use std::collections::{HashMap, HashSet};

use windows::core::HSTRING;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{GetPhysicallyInstalledSystemMemory, GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::snapshot::{
    CpuTopology, DiskDetails, DriverDetails, GpuAdapterInfo, MemoryDetails, StaticDetails, StaticInfo,
};
use crate::topology::{firmware_virtualization_enabled, hypervisor_present};
use crate::wmi::{get, ComGuard, WmiRow, WmiServices};

/// DXGI_ADAPTER_FLAG_SOFTWARE：軟體轉譯器（例如 Microsoft Basic Render Driver）。
const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;

/// DXGI 列舉到的一張介面卡的原始描述（尚未過濾軟體轉譯器、尚未去重）。
pub(crate) struct RawAdapter {
    pub luid: String,
    pub name: String,
    pub dedicated: u64,
    pub shared: u64,
    pub flags: u32,
    /// PCI 廠商代碼（0x10DE NVIDIA、0x8086 Intel）。
    pub vendor_id: u32,
}

impl StaticInfo {
    /// 【行為】查好快的部分（拓撲、記憶體總量、DXGI 介面卡）並回傳；不碰 WMI，通常在 100 毫秒內完成。
    ///   DXGI 失敗時 gpus 為空、all_dxgi_luids 為空，不 panic。
    pub fn create() -> StaticInfo {
        let (visible, _) = memory_status();
        let installed = installed_memory().unwrap_or(visible);
        let topo = CpuTopology::detect();
        let adapters = raw_adapters();
        let all_luids: HashSet<String> = adapters.iter().map(|a| a.luid.clone()).collect();
        let mut gpus: Vec<GpuAdapterInfo> = Vec::new();
        for a in &adapters {
            if a.flags & DXGI_ADAPTER_FLAG_SOFTWARE != 0 {
                continue;
            }
            // 同一張實體卡可能被列舉兩次（不同輸出），以 LUID 去重
            if gpus.iter().any(|g| g.luid == a.luid) {
                continue;
            }
            gpus.push(GpuAdapterInfo {
                index: gpus.len() as u32,
                luid: a.luid.clone(),
                name: a.name.clone(),
                dedicated_total: a.dedicated,
                shared_total: a.shared,
            });
        }
        let virtualization = firmware_virtualization_enabled() || hypervisor_present();
        StaticInfo::new(topo, installed, visible, gpus, all_luids, virtualization)
    }

    /// 【何時能呼叫】create 之後，建議在背景執行緒（WMI 查詢約需一到數秒）；details 只會被設定一次，重複呼叫第二次起沒有效果。
    /// 【行為】用 WMI 補記憶體、磁碟、驅動程式與 NPU 名稱，整包放進 details；每一項各自失敗不影響其他項，
    ///   失敗的項目維持 None／空集合。內部開一條專用執行緒並初始化 COM，所以在任何呼叫端執行緒（含 STA）都安全。
    pub fn load_details(&self) {
        if self.details.get().is_some() {
            return;
        }
        let details = std::thread::scope(|s| {
            s.spawn(|| self.query_details()).join().unwrap_or_default()
        });
        let _ = self.details.set(details);
    }

    fn query_details(&self) -> StaticDetails {
        let _com = ComGuard::new();
        let mut d = StaticDetails::default();
        let cim = WmiServices::connect(r"root\cimv2").ok();
        let storage = WmiServices::connect(r"root\Microsoft\Windows\Storage").ok();
        if let Some(cim) = &cim {
            d.memory = query_memory(cim, self.installed_memory, self.visible_memory);
            d.npu_name = query_npu_name(cim);
            d.drivers = query_drivers(cim);
        }
        if let (Some(cim), Some(storage)) = (&cim, &storage) {
            d.disks = query_disks(cim, storage);
        }
        d
    }
}

/// 【行為】作業系統回報的（可用實體記憶體總量, 目前可用量），單位位元組；呼叫失敗時回傳 (0, 0)。
pub(crate) fn memory_status() -> (u64, u64) {
    let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut ms) }.is_err() {
        return (0, 0);
    }
    (ms.ullTotalPhys, ms.ullAvailPhys)
}

/// 主機板上實際安裝的記憶體（位元組），含硬體保留的部分；查不到回傳 None。
fn installed_memory() -> Option<u64> {
    let mut kb = 0u64;
    unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) }.ok()?;
    Some(kb * 1024)
}

/// 【行為】列舉所有 DXGI 介面卡（含軟體轉譯器、不去重）；DXGI 不可用時回傳空清單。
/// 【設計備註】DedicatedVideoMemory 與 SharedSystemMemory 在 windows crate 是 usize，直接轉 u64 不會像 C# 的 uint 路徑那樣在 4 GB 溢位。
pub(crate) fn raw_adapters() -> Vec<RawAdapter> {
    let mut list = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return list };
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else { continue };
        let end = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
        list.push(RawAdapter {
            luid: StaticInfo::luid_key(d.AdapterLuid.HighPart, d.AdapterLuid.LowPart),
            name: String::from_utf16_lossy(&d.Description[..end]).trim().to_string(),
            dedicated: d.DedicatedVideoMemory as u64,
            shared: d.SharedSystemMemory as u64,
            flags: d.Flags,
            vendor_id: d.VendorId,
        });
    }
    list
}

fn to_u32(v: Option<&str>) -> Option<u32> {
    v.and_then(|s| s.trim().parse::<i64>().ok()).and_then(|n| u32::try_from(n).ok())
}

fn to_i64(v: Option<&str>) -> Option<i64> {
    v.and_then(|s| s.trim().parse::<i64>().ok())
}

fn rows(svc: &WmiServices, wql: &str) -> Vec<WmiRow> {
    svc.query(wql).unwrap_or_default()
}

fn query_memory(cim: &WmiServices, installed: u64, visible: u64) -> Option<MemoryDetails> {
    let modules = cim.query("SELECT ConfiguredClockSpeed, Speed, FormFactor, SMBIOSMemoryType FROM Win32_PhysicalMemory").ok()?;
    let (mut speed, mut slots_used) = (None, 0u32);
    let (mut form, mut mtype): (Option<String>, Option<String>) = (None, None);
    for o in &modules {
        slots_used += 1;
        if speed.is_none() {
            speed = match to_u32(get(o, "ConfiguredClockSpeed")) {
                Some(c) if c > 0 => Some(c),
                _ => to_u32(get(o, "Speed")),
            };
        }
        if form.is_none() {
            form = match to_u32(get(o, "FormFactor")) {
                Some(8) => Some("DIMM".into()),
                Some(12) => Some("SODIMM".into()),
                _ => None,
            };
        }
        if mtype.is_none() {
            mtype = match to_u32(get(o, "SMBIOSMemoryType")) {
                Some(26) => Some("DDR4".into()),
                Some(34) => Some("DDR5".into()),
                Some(35) => Some("LPDDR5".into()),
                Some(30) => Some("LPDDR4".into()),
                Some(24) => Some("DDR3".into()),
                _ => None,
            };
        }
    }
    let mut slots_total: Option<u32> = None;
    for o in rows(cim, "SELECT MemoryDevices FROM Win32_PhysicalMemoryArray") {
        slots_total = Some(slots_total.unwrap_or(0) + to_u32(get(&o, "MemoryDevices")).unwrap_or(0));
    }
    Some(MemoryDetails {
        memory_type: mtype,
        speed_mts: speed,
        slots_used: Some(slots_used),
        slots_total,
        form_factor: form,
        hardware_reserved: installed.saturating_sub(visible),
    })
}

fn query_disks(cim: &WmiServices, storage: &WmiServices) -> HashMap<u32, DiskDetails> {
    let mut letters: HashMap<u32, Vec<char>> = HashMap::new();
    for o in rows(storage, "SELECT DiskNumber, DriveLetter FROM MSFT_Partition") {
        let Some(disk) = to_u32(get(&o, "DiskNumber")) else { continue };
        let code = to_u32(get(&o, "DriveLetter")).unwrap_or(0);
        let Some(letter) = char::from_u32(code).filter(|c| c.is_alphabetic()) else { continue };
        letters.entry(disk).or_default().push(letter.to_ascii_uppercase());
    }
    let page_file_letters: HashSet<char> = rows(cim, "SELECT Name FROM Win32_PageFileUsage")
        .iter()
        .filter_map(|o| get(o, "Name").and_then(|n| n.chars().next()))
        .filter(|c| c.is_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let system_letter = std::env::var("SystemRoot")
        .ok()
        .and_then(|p| p.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('C');

    let mut result = HashMap::new();
    for o in rows(storage, "SELECT DeviceId, FriendlyName, MediaType, BusType, Size FROM MSFT_PhysicalDisk") {
        let Some(index) = get(&o, "DeviceId").and_then(|s| s.trim().parse::<u32>().ok()) else { continue };
        let media = to_u32(get(&o, "MediaType")).unwrap_or(0);
        let bus = to_u32(get(&o, "BusType")).unwrap_or(0);
        let mut kind = match media {
            4 => "SSD",
            3 => "HDD",
            _ => "磁碟",
        }
        .to_string();
        if bus == 17 {
            kind += " (NVMe)";
        } else if bus == 7 {
            kind += " (USB)";
        }
        let my_letters = letters.get(&index).cloned().unwrap_or_default();
        let formatted: u64 = my_letters.iter().filter_map(|&c| volume_total_size(c)).sum();
        result.insert(
            index,
            DiskDetails {
                index,
                model: get(&o, "FriendlyName").map(|s| s.trim().to_string()),
                size: to_i64(get(&o, "Size")).and_then(|n| u64::try_from(n).ok()),
                disk_type: kind,
                formatted: (formatted > 0).then_some(formatted),
                is_system: my_letters.contains(&system_letter),
                has_page_file: my_letters.iter().any(|c| page_file_letters.contains(c)),
            },
        );
    }
    result
}

/// 某個磁碟機代號的磁碟區總容量（位元組）；磁碟區沒就緒或讀不到回傳 None（對應 C# DriveInfo.IsReady 為 false 的略過）。
fn volume_total_size(letter: char) -> Option<u64> {
    let root = HSTRING::from(format!("{letter}:\\"));
    let mut total = 0u64;
    unsafe { GetDiskFreeSpaceExW(&root, None, Some(&mut total), None) }.ok()?;
    Some(total)
}

fn query_npu_name(cim: &WmiServices) -> Option<String> {
    rows(cim, "SELECT Name FROM Win32_PnPEntity WHERE PNPClass = 'ComputeAccelerator'")
        .iter()
        .filter_map(|o| get(o, "Name"))
        .find(|n| !n.trim().is_empty())
        .map(|n| n.to_string())
}

fn query_drivers(cim: &WmiServices) -> HashMap<String, DriverDetails> {
    let mut result = HashMap::new();
    let wql = "SELECT DeviceName, DeviceID, DriverVersion, DriverDate FROM Win32_PnPSignedDriver WHERE DeviceClass = 'DISPLAY' OR DeviceClass = 'COMPUTEACCELERATOR'";
    for o in rows(cim, wql) {
        let name = get(&o, "DeviceName").map(|s| s.trim().to_string()).unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        result.insert(
            name,
            DriverDetails {
                version: get(&o, "DriverVersion").map(|s| s.to_string()),
                date: get(&o, "DriverDate").and_then(format_cim_date),
                location: get(&o, "DeviceID").and_then(|id| cim.device_location(id)),
            },
        );
    }
    result
}

/// 把 CIM 日期時間（例如 20251009000000.000000-000）的前 8 碼轉成「2025/10/9」（月日不補零）；格式不對或日期不存在回傳 None。
fn format_cim_date(s: &str) -> Option<String> {
    let head = s.get(..8)?;
    if !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (y, m, d): (u32, u32, u32) = (head[..4].parse().ok()?, head[4..6].parse().ok()?, head[6..8].parse().ok()?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if leap { 29 } else { 28 },
        _ => return None,
    };
    if y == 0 || d == 0 || d > days {
        return None;
    }
    Some(format!("{y}/{m}/{d}"))
}

#[cfg(test)]
mod tests {
    use super::format_cim_date;

    #[test]
    fn cim_date_formats_without_padding() {
        assert_eq!(format_cim_date("20251009000000.000000-000").as_deref(), Some("2025/10/9"));
        assert_eq!(format_cim_date("20260230000000.000000-000"), None);
        assert_eq!(format_cim_date("abc"), None);
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 DXGI 的 DedicatedVideoMemory 在 C# 的 Vortice 是 PointerUSize，直接轉 long 會經過 uint、超過 4 GB 就溢位；
//   Rust 的 windows crate 給 usize，沒有這個陷阱。本機實測 GTX 1050 Ti 專用 4198498304 位元組（> 2^32），驗證沒溢位。
// 2026-12-10 NPU（Intel AI Boost）不在 DXGI 列舉裡，只以「GPU 計數器裡有、DXGI 沒有」的 LUID 辨認；
//   名稱另由 WMI 的 ComputeAccelerator 類別補。軟體轉譯器（Basic Render Driver）也會出現在計數器裡，所以比對用 all_dxgi_luids（含軟體）。
// 2026-12-10 C# 版 drivers 字典是不分大小寫的（OrdinalIgnoreCase）；snapshot.rs 的 drivers 是普通 HashMap，查表時要用 WMI DeviceName 的原樣大小寫。
// 2026-12-10 驅動程式日期格式「2025/10/9」（月日不補零）依 snapshot.rs 的契約註解；C# 版存 DateTime，由畫面端格式化。
// #endregion
