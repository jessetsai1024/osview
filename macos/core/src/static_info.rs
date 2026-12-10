//! 啟動時查一次的系統資訊：CPU 拓撲（哪些邏輯處理器是效能核心）、快取、時脈上限、機型、macOS 版本、GPU 核心數。

use core_foundation::string::CFString;

use crate::ffi::*;
use crate::ioreport::FreqTables;
use crate::sys::{sysctl_string, sysctl_u64};
use osview_model::{CoreInfo, CpuTopology, StaticInfo};

/// 【行為】查好所有靜態資訊並回傳（StaticInfo, 時脈表）；時脈表另外交給 IOReport 取樣用。約數毫秒，不啟動子行程。
///   讀不到的欄位：字串給空字串、數字給 0、Option 給 None。
pub(crate) fn create() -> (StaticInfo, FreqTables) {
    let tables = FreqTables::load();
    let cpu = CpuTopology {
        name: sysctl_string("machdep.cpu.brand_string").unwrap_or_default(),
        cores: detect_cores(),
        p_l1d: sysctl_u64("hw.perflevel0.l1dcachesize").unwrap_or(0),
        p_l2: sysctl_u64("hw.perflevel0.l2cachesize").unwrap_or(0),
        e_l1d: sysctl_u64("hw.perflevel1.l1dcachesize").unwrap_or(0),
        e_l2: sysctl_u64("hw.perflevel1.l2cachesize").unwrap_or(0),
        p_max_mhz: FreqTables::max(&tables.p),
        e_max_mhz: FreqTables::max(&tables.e),
    };
    let info = StaticInfo {
        cpu,
        model_name: model_name(),
        model_id: sysctl_string("hw.model").unwrap_or_default(),
        os_version: sysctl_string("kern.osproductversion").unwrap_or_default(),
        memory_total: sysctl_u64("hw.memsize").unwrap_or(0),
        gpu_cores: gpu_core_count(),
        gpu_max_mhz: FreqTables::max(&tables.gpu).filter(|m| *m > 0.0),
    };
    (info, tables)
}

/// 依邏輯處理器編號排好的核心清單。先讀 IODeviceTree 的 cpus 節點（每顆有 logical-cpu-id 與 cluster-type），
/// 讀不到時退回 sysctl 的 perflevel 核心數，假設節能核心排在前面。
fn detect_cores() -> Vec<CoreInfo> {
    let mut found: Vec<(usize, bool)> = Vec::new();
    if let Some(cpus) = entry_from_path("IODeviceTree:/cpus") {
        for c in cpus.children(c"IODeviceTree") {
            c.with_properties(|p| {
                let id = cf_i64(dict_get(p, "logical-cpu-id"));
                let kind = cf_data(dict_get(p, "cluster-type")).and_then(|b| b.first().copied());
                if let (Some(id), Some(kind)) = (id, kind) {
                    found.push((id as usize, kind == b'P'));
                }
            });
        }
    }
    found.sort_by_key(|(id, _)| *id);
    let ids_ok = !found.is_empty() && found.iter().enumerate().all(|(i, (id, _))| i == *id);
    if !ids_ok {
        let p = sysctl_u64("hw.perflevel0.logicalcpu").unwrap_or(0) as usize;
        let e = sysctl_u64("hw.perflevel1.logicalcpu").unwrap_or(0) as usize;
        let total = sysctl_u64("hw.logicalcpu").unwrap_or((p + e) as u64) as usize;
        let e = e.min(total);
        found = (0..total).map(|i| (i, i >= e)).collect();
    }
    let (mut pi, mut ei) = (0, 0);
    found
        .into_iter()
        .map(|(index, is_performance)| {
            let k = if is_performance { &mut pi } else { &mut ei };
            let cluster_index = *k;
            *k += 1;
            CoreInfo { index, is_performance, cluster_index }
        })
        .collect()
}

/// 機型名稱：IODeviceTree:/product 的 product-name（例如「Mac mini (2024)」），去掉括號裡的年份規格只留「Mac mini」。
fn model_name() -> String {
    let Some(product) = entry_from_path("IODeviceTree:/product") else { return String::new() };
    let mut name = String::new();
    product.with_properties(|p| {
        for key in ["product-name", "product-description"] {
            if let Some(b) = cf_data(dict_get(p, key)) {
                let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                name = String::from_utf8_lossy(&b[..end]).trim().to_string();
                if !name.is_empty() {
                    break;
                }
            }
        }
    });
    match name.find(" (") {
        Some(i) if name.ends_with(')') => name[..i].trim().to_string(),
        _ => name,
    }
}

/// GPU 核心數：IOAccelerator 節點的 gpu-core-count。
fn gpu_core_count() -> Option<u32> {
    let key = CFString::new("gpu-core-count");
    services("IOAccelerator").iter().find_map(|a| cf_i64(a.property(&key).get())).filter(|n| *n > 0).map(|n| n as u32)
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 product-name 不在 IOPlatformExpertDevice，而在 IODeviceTree:/product，值是 CFData「Mac mini (2024)」（含 NUL）。
//   畫面要「Mac mini」，所以去掉結尾的括號段。別改成跑 system_profiler（子行程太慢）。
// 2026-12-10 M4：cpu0～5 的 cluster-type 是 "E"、cpu6～9 是 "P"；hw.perflevel0 是效能、perflevel1 是節能。
// #endregion
