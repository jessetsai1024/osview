//! CPU 拓撲偵測：型號、插槽數、核心與邏輯處理器的對應、P/E 類型、各層快取總量。對應 C# 版 Sampling/CpuTopology.cs。
//! 資料型別 CpuTopology 與 CoreInfo 定義在 snapshot.rs，這裡只補偵測函式。

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, LOGICAL_PROCESSOR_RELATIONSHIP, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{GetActiveProcessorCount, IsProcessorFeaturePresent};

use crate::snapshot::{CoreInfo, CpuTopology};

/// GetLogicalProcessorInformationEx 的關係種類：實體核心。
const RELATION_PROCESSOR_CORE: i32 = 0;
/// 關係種類：快取。
const RELATION_CACHE: i32 = 2;
/// 關係種類：處理器插槽（封裝）。
const RELATION_PROCESSOR_PACKAGE: i32 = 3;
/// IsProcessorFeaturePresent：韌體已啟用虛擬化。
const PF_VIRT_FIRMWARE_ENABLED: u32 = 21;
/// GetActiveProcessorCount 的「所有群組」參數。
const ALL_PROCESSOR_GROUPS: u16 = 0xFFFF;

impl CpuTopology {
    /// 【行為】向作業系統查詢並組出拓撲；任何一項查不到時用保守的預設值（名稱「CPU」、空清單、快取 0），不會 panic。
    /// 【設計備註】P/E 由作業系統回報的 EfficiencyClass 判斷（數字越大越偏效能），不假設編號 0～5 就是 P-core；
    ///   所有核心 EfficiencyClass 都一樣（非混合架構）時全部算效能核心。只處理處理器群組 0（遮罩只讀 64 位元）。
    pub fn detect() -> CpuTopology {
        let cores = read_cores();
        let logical = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        CpuTopology {
            name: read_name(),
            sockets: count_records(RELATION_PROCESSOR_PACKAGE).max(1) as u32,
            cores,
            logical_processors: logical,
            cache_bytes_by_level: read_caches(),
        }
    }
}

/// 【行為】韌體是否已啟用虛擬化（IsProcessorFeaturePresent 的 PF_VIRT_FIRMWARE_ENABLED）。
///   Hyper-V 執行時韌體旗標會回報 false，所以呼叫端還要另外看 hypervisor 位元。
pub(crate) fn firmware_virtualization_enabled() -> bool {
    unsafe { IsProcessorFeaturePresent(windows::Win32::System::Threading::PROCESSOR_FEATURE_ID(PF_VIRT_FIRMWARE_ENABLED)).as_bool() }
}

/// 【行為】CPUID 第 1 項 ECX 的 bit 31（hypervisor present）；非 x86_64 一律 false。
pub(crate) fn hypervisor_present() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        (std::arch::x86_64::__cpuid(1).ecx & (1 << 31)) != 0
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn read_name() -> String {
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if rc.0 != 0 {
        return "CPU".into();
    }
    let text = unsafe { PCWSTR(buf.as_ptr()).to_string() }.unwrap_or_default();
    let text = text.trim();
    if text.is_empty() { "CPU".into() } else { text.into() }
}

fn read_cores() -> Vec<CoreInfo> {
    let mut raw: Vec<(u8, u64)> = Vec::new();
    for_each_record(RELATION_PROCESSOR_CORE, |rec| {
        // PROCESSOR_RELATIONSHIP 自記錄起點 +8：Flags、+9：EfficiencyClass；GROUP_AFFINITY.Mask 在 +32
        let eff = rec[9];
        let mask = u64::from_le_bytes(rec[32..40].try_into().unwrap());
        raw.push((eff, mask));
    });
    let max_eff = raw.iter().map(|r| r.0).max().unwrap_or(0);
    raw.iter()
        .enumerate()
        .map(|(index, &(eff, mask))| CoreInfo {
            index,
            is_performance: eff == max_eff,
            efficiency_class: eff,
            logical_processors: (0..64u32).filter(|i| mask & (1u64 << i) != 0).collect(),
        })
        .collect()
}

fn read_caches() -> [u64; 3] {
    let mut sums = [0u64; 3];
    for_each_record(RELATION_CACHE, |rec| {
        // CACHE_RELATIONSHIP 自記錄起點 +8：Level（byte）、+12：CacheSize（uint）
        let level = rec[8] as usize;
        let size = u32::from_le_bytes(rec[12..16].try_into().unwrap()) as u64;
        if (1..=3).contains(&level) {
            sums[level - 1] += size;
        }
    });
    sums
}

fn count_records(relationship: i32) -> usize {
    let mut n = 0;
    for_each_record(relationship, |_| n += 1);
    n
}

/// 走訪 GetLogicalProcessorInformationEx 回傳的可變長度記錄串；visit 拿到每筆記錄的完整位元組（含 8 位元組表頭）。
fn for_each_record(relationship: i32, mut visit: impl FnMut(&[u8])) {
    let rel = LOGICAL_PROCESSOR_RELATIONSHIP(relationship);
    let mut len = 0u32;
    // 第一次只為了問需要多大的緩衝區，預期以 ERROR_INSUFFICIENT_BUFFER 失敗
    let _ = unsafe { GetLogicalProcessorInformationEx(rel, None, &mut len) };
    if len == 0 {
        return;
    }
    // 用 u64 陣列確保對齊
    let mut storage = vec![0u64; (len as usize).div_ceil(8)];
    let ptr = storage.as_mut_ptr() as *mut SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX;
    if unsafe { GetLogicalProcessorInformationEx(rel, Some(ptr), &mut len) }.is_err() {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(storage.as_ptr() as *const u8, len as usize) };
    let mut offset = 0usize;
    while offset + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        if size == 0 || offset + size > bytes.len() {
            break;
        }
        visit(&bytes[offset..offset + size]);
        offset += size;
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 探測結果（C# 版 --probe）：本機 P-core 是邏輯處理器 0、1、10～13，不是 0～5；一律以 EfficiencyClass 分組（最大者為 P）。
// 2026-12-10 SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX 位移（x64，自記錄起點）：Relationship +0、Size +4；
//   核心：Flags +8、EfficiencyClass +9、GroupMask[0].Mask +32；快取：Level +8、CacheSize +12。與 C# 版手算位移相同。
// 2026-12-10 CPUID.1:ECX[31] 是 hypervisor 位元；Hyper-V 開著時 PF_VIRT_FIRMWARE_ENABLED 會回 false，所以兩者取 OR。
// #endregion
