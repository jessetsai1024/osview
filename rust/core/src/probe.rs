//! 診斷傾印（對應 C# 版 Diagnostics/Probe.cs）：把每個資料來源的原始讀值寫成文字檔，與 C# 版並排對照。
//! 章節與 C# 版相同（環境、CPU 拓撲、PDH、DXGI 介面卡、網路介面卡、WMI），最後的 LibreHardwareMonitor 一節換成感測器（PawnIO／NVML）。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::nics::list_adapters;
use crate::pawnio::is_elevated;
use crate::pdh::PdhQuery;
use crate::sensors::TempSource;
use crate::snapshot::CpuTopology;
use crate::static_info::raw_adapters;
use crate::topology::firmware_virtualization_enabled;
use crate::wmi::{ComGuard, WmiServices};

/// probe 要讀的 PDH 計數器（與 C# 版探測及取樣引擎用的相同）。
const PDH_PATHS: [&str; 24] = [
    r"\Processor Information(*)\% Processor Utility",
    r"\Processor Information(*)\% Processor Performance",
    r"\Processor Information(*)\Processor Frequency",
    r"\System\Processes",
    r"\System\Threads",
    r"\Process(_Total)\Handle Count",
    r"\Memory\Committed Bytes",
    r"\Memory\Commit Limit",
    r"\Memory\Modified Page List Bytes",
    r"\Memory\Standby Cache Core Bytes",
    r"\Memory\Standby Cache Normal Priority Bytes",
    r"\Memory\Standby Cache Reserve Bytes",
    r"\Memory\Free & Zero Page List Bytes",
    r"\Memory\Pool Paged Bytes",
    r"\Memory\Pool Nonpaged Bytes",
    r"\PhysicalDisk(*)\% Idle Time",
    r"\PhysicalDisk(*)\Avg. Disk sec/Transfer",
    r"\PhysicalDisk(*)\Disk Read Bytes/sec",
    r"\PhysicalDisk(*)\Disk Write Bytes/sec",
    r"\Network Interface(*)\Bytes Sent/sec",
    r"\Network Interface(*)\Bytes Received/sec",
    r"\GPU Engine(*)\Utilization Percentage",
    r"\GPU Adapter Memory(*)\Dedicated Usage",
    r"\GPU Adapter Memory(*)\Shared Usage",
];

/// 寫出完整的診斷檔；見 sampler::probe 的契約。
pub(crate) fn run(path: &Path) -> std::io::Result<()> {
    let mut sb = String::new();
    section(&mut sb, "環境", |sb| {
        let t = unsafe { GetLocalTime() };
        let _ = writeln!(sb, "時間 {:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
        let _ = writeln!(sb, "管理員 {}", cap(is_elevated()));
        let _ = writeln!(sb, "OS {}", os_version());
        let _ = writeln!(sb, "實作 Rust（osview-core）");
        Ok(())
    });
    section(&mut sb, "CPU 拓撲", |sb| {
        let t = CpuTopology::detect();
        let _ = writeln!(
            sb,
            "名稱 {}；插槽 {}；核心 {}（P {} / E {}）；邏輯 {}；虛擬化 {}",
            t.name,
            t.sockets,
            t.cores.len(),
            t.performance_core_count(),
            t.efficient_core_count(),
            t.logical_processors,
            cap(firmware_virtualization_enabled())
        );
        let _ = writeln!(sb, "快取 L1 {}、L2 {}、L3 {}", t.cache_bytes_by_level[0], t.cache_bytes_by_level[1], t.cache_bytes_by_level[2]);
        for c in &t.cores {
            let lps: Vec<String> = c.logical_processors.iter().map(|l| l.to_string()).collect();
            let _ = writeln!(sb, "  core {}: eff={} P={} LP=[{}]", c.index, c.efficiency_class, cap(c.is_performance), lps.join(","));
        }
        Ok(())
    });
    section(&mut sb, "PDH", probe_pdh);
    section(&mut sb, "DXGI 介面卡", |sb| {
        let list = raw_adapters();
        if list.is_empty() {
            return Err("DXGI 沒有列舉到任何介面卡（或工廠建立失敗）".into());
        }
        for (i, a) in list.iter().enumerate() {
            let flags = match a.flags {
                0 => "None".to_string(),
                2 => "Software".to_string(),
                f => f.to_string(),
            };
            let _ = writeln!(
                sb,
                "  [{i}] {} luid=0x{} dedicated={} shared={} flags={flags} vendor=0x{:04X}",
                a.name,
                a.luid.trim_start_matches("luid_0x"),
                a.dedicated,
                a.shared,
                a.vendor_id
            );
        }
        Ok(())
    });
    section(&mut sb, "網路介面卡", |sb| {
        for n in list_adapters() {
            let _ = writeln!(
                sb,
                "  {} | {} | {} | {} | {} | {}",
                n.name,
                n.description,
                n.type_name(),
                n.status_name(),
                n.receive_link_speed as i64,
                n.addresses.join(" ")
            );
        }
        Ok(())
    });
    section(&mut sb, "WMI", probe_wmi);
    section(&mut sb, "感測器（PawnIO／NVML，取代 LibreHardwareMonitor）", probe_sensors);

    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(sb.replace('\n', "\r\n").as_bytes());
    std::fs::write(path, bytes)
}

/// 每一節各自攔錯：回傳 Err 或 panic 都只記在文字裡，不影響其他節。
fn section(sb: &mut String, title: &str, body: impl FnOnce(&mut String) -> Result<(), String>) {
    let _ = writeln!(sb, "== {title} ==");
    let mut local = String::new();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&mut local)));
    sb.push_str(&local);
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = writeln!(sb, "  錯誤：{e}");
        }
        Err(_) => {
            let _ = writeln!(sb, "  錯誤：這一節發生 panic");
        }
    }
    sb.push('\n');
}

fn cap(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

/// 同 .NET 的 "0.###"：最多三位小數、去掉尾端的 0。
fn fmt3(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" { "0".into() } else { s.into() }
}

/// 同 .NET 的 "0.##"。
fn fmt2(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" { "0".into() } else { s.into() }
}

fn reg_string(sub: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let sub = windows::core::HSTRING::from(sub);
    let name = windows::core::HSTRING::from(name);
    let rc = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, &sub, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
    };
    if rc.0 != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn reg_dword(sub: &str, name: &str) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    let sub = windows::core::HSTRING::from(sub);
    let name = windows::core::HSTRING::from(name);
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &sub, &name, RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as *mut _), Some(&mut size)) };
    (rc.0 == 0).then_some(v)
}

/// 仿 .NET Environment.OSVersion 的寫法（Microsoft Windows NT 10.0.組建.修訂）；從登錄取組建號。
fn os_version() -> String {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = reg_string(key, "CurrentBuildNumber").unwrap_or_else(|| "?".into());
    let ubr = reg_dword(key, "UBR");
    match ubr {
        Some(u) => format!("Microsoft Windows NT 10.0.{build}（UBR {u}）"),
        None => format!("Microsoft Windows NT 10.0.{build}"),
    }
}

fn probe_pdh(sb: &mut String) -> Result<(), String> {
    let q = PdhQuery::new()?;
    let mut counters: Vec<(&str, Option<crate::pdh::PdhCounter>)> = PDH_PATHS.iter().map(|p| (*p, q.try_add(p))).collect();
    q.collect();
    std::thread::sleep(Duration::from_millis(1000));
    q.collect();
    for (p, c) in counters.iter_mut() {
        let Some(c) = c else {
            let _ = writeln!(sb, "  {p}: <無法加入>");
            continue;
        };
        let items = c.read_array(true);
        if p.starts_with(r"\GPU Engine") {
            // 每個行程一個執行個體，太多；改成依 luid + 引擎彙總
            let mut agg: BTreeMap<String, f64> = BTreeMap::new();
            for (inst, v) in &items {
                let key = inst.find("luid_").map_or(inst.as_str(), |i| &inst[i..]).to_string();
                *agg.entry(key).or_insert(0.0) += v;
            }
            let _ = writeln!(sb, "  {p}: {} 個執行個體，彙總：", items.len());
            for (k, v) in &agg {
                let _ = writeln!(sb, "    {k} = {}", fmt2(*v));
            }
            continue;
        }
        let _ = writeln!(sb, "  {p}:");
        for (inst, v) in &items {
            let _ = writeln!(sb, "    [{inst}] = {}", fmt3(*v));
        }
    }
    Ok(())
}

fn probe_wmi(sb: &mut String) -> Result<(), String> {
    // 在專用執行緒上跑，避免與呼叫端執行緒的 COM 套間模式衝突
    let text = std::thread::scope(|s| {
        s.spawn(|| {
            let _com = ComGuard::new();
            let mut out = String::new();
            let queries: [(&str, &str); 6] = [
                (r"root\cimv2", "SELECT Capacity, ConfiguredClockSpeed, Speed, FormFactor, SMBIOSMemoryType, DeviceLocator FROM Win32_PhysicalMemory"),
                (r"root\cimv2", "SELECT MemoryDevices FROM Win32_PhysicalMemoryArray"),
                (r"root\Microsoft\Windows\Storage", "SELECT DeviceId, FriendlyName, MediaType, BusType, Size FROM MSFT_PhysicalDisk"),
                (r"root\cimv2", "SELECT Name, DriverVersion, DriverDate, PNPDeviceID FROM Win32_VideoController"),
                (r"root\cimv2", "SELECT Name, PNPClass, PNPDeviceID FROM Win32_PnPEntity WHERE PNPClass = 'ComputeAccelerator'"),
                (r"root\cimv2", "SELECT Name FROM Win32_PageFileUsage"),
            ];
            for (scope, wql) in queries {
                let _ = writeln!(out, "  {wql}");
                match WmiServices::connect(scope).and_then(|s| s.query(wql)) {
                    Ok(rows) => {
                        for r in rows {
                            let cells: Vec<String> = r.iter().map(|(n, v)| format!("{n}={}", v.as_deref().unwrap_or(""))).collect();
                            let _ = writeln!(out, "    {}", cells.join(" | "));
                        }
                    }
                    Err(e) => {
                        let _ = writeln!(out, "    錯誤：{e}");
                    }
                }
            }
            out
        })
        .join()
        .unwrap_or_else(|_| "  錯誤：WMI 執行緒 panic\n".into())
    });
    sb.push_str(&text);
    Ok(())
}

fn probe_sensors(sb: &mut String) -> Result<(), String> {
    let topo = CpuTopology::detect();
    let src = TempSource::open(&topo);
    let _ = writeln!(sb, "  提權 {}", cap(is_elevated()));
    match &src.pawn_error {
        None => {
            let _ = writeln!(sb, "  PawnIO 已開啟（IntelMSR 模組；每顆核心用它的第一個邏輯處理器讀 MSR）");
        }
        Some(e) => {
            let _ = writeln!(sb, "  PawnIO 無法使用：{e}（CPU 溫度為 null）");
        }
    }
    if let Some(rep) = src.read_msr_report() {
        let _ = writeln!(sb, "  IA32_THERM_STATUS(0x19C) / MSR_TEMPERATURE_TARGET(0x1A2) / IA32_PACKAGE_THERM_STATUS(0x1B1)");
        let fmt_raw = |r: Option<u64>| r.map_or("讀取失敗".to_string(), |v| format!("0x{v:016X}"));
        for c in &rep.cores {
            let kind = if topo.cores[c.core].is_performance { "P" } else { "E" };
            let temp = c.readout.map_or("null".to_string(), |r| format!("{}", c.tjmax as i64 - r as i64));
            let readout = c.readout.map_or("無效".to_string(), |r| r.to_string());
            let _ = writeln!(
                sb,
                "    core {:<2} ({kind}) LP={:<2} status={} readout={readout} target={} TjMax={} => {temp} °C",
                c.core,
                c.lp,
                fmt_raw(c.status_raw),
                fmt_raw(c.target_raw),
                c.tjmax
            );
        }
        let ptemp = rep.package_readout.map_or("null".to_string(), |r| format!("{}", rep.package_tjmax as i64 - r as i64));
        let _ = writeln!(
            sb,
            "    package status={} readout={} TjMax={} => {ptemp} °C",
            fmt_raw(rep.package_raw),
            rep.package_readout.map_or("無效".to_string(), |r| r.to_string()),
            rep.package_tjmax
        );
        let readings = src.read();
        let _ = writeln!(sb, "  彙整後（與 Sampler 用的相同）：package={:?} cores={:?}", readings.package, readings.cores);
    }
    match &src.nvml_error {
        None => {
            if let Some((names, temps)) = src.nvml_report() {
                let _ = writeln!(sb, "  NVML 已初始化，裝置 {} 張", names.len());
                for n in &names {
                    match temps.get(&n.to_lowercase()) {
                        Some(t) => {
                            let _ = writeln!(sb, "    {n} = {t} °C");
                        }
                        None => {
                            let _ = writeln!(sb, "    {n} = null");
                        }
                    }
                }
            }
        }
        Some(e) => {
            let _ = writeln!(sb, "  NVML 無法使用：{e}（NVIDIA GPU 溫度為 null）");
        }
    }
    let _ = writeln!(sb, "  Intel 內顯溫度：不支援（C# 版也沒有），固定 null");
    Ok(())
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 與 C# 版 Probe 的差異：OS 一行改讀登錄的組建號（.NET 的 Environment.OSVersion 在 Rust 沒有對應）；
//   最後一節從 LibreHardwareMonitor 換成感測器（PawnIO／NVML），列出每顆核心的 MSR 原始值、TjMax 與換算後溫度；
//   WMI 屬性順序由 WMI 列舉決定（字母序），與 .NET 的 PropertyData 順序一致。
// 2026-12-10 PDH 彙總（GPU Engine）依 luid_ 起算的子字串分組加總，用 BTreeMap 做位元組序排序；C# 版 OrderBy 用文化排序，極少數情況順序可能不同。
// 2026-12-10 比對基準：D:\Workspace\osview\probe.txt（未提權）與 probe-admin.txt（提權）是 C# 版的輸出。
// #endregion
