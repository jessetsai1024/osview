//! GPU 使用率與記憶體：IOAccelerator 節點的 PerformanceStatistics 字典（不需權限）。

use core_foundation::string::CFString;
use core_foundation_sys::dictionary::CFDictionaryRef;

use crate::ffi::*;

/// PerformanceStatistics 裡用得到的幾項。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GpuStats {
    /// Device Utilization %。
    pub device: f32,
    /// Renderer Utilization %。
    pub renderer: f32,
    /// Tiler Utilization %。
    pub tiler: f32,
    /// In use system memory（位元組）。
    pub in_use: u64,
    /// Alloc system memory（位元組）。
    pub alloc: u64,
}

/// 【職責】持有 IOAccelerator 節點，每次只讀它的 PerformanceStatistics 一個屬性。
/// 【生命週期】Engine 建立時找一次節點，之後一直持有；找不到 GPU 時 open 回 None。
/// 【執行緒】只在取樣執行緒上用。
pub(crate) struct GpuReader {
    accel: IoObject,
    key: CFString,
    device: CFString,
    renderer: CFString,
    tiler: CFString,
    in_use: CFString,
    alloc: CFString,
}

// SAFETY：CFString 鍵建好後不再修改、IoObject 是 Mach port；同一時間只由一條執行緒使用（見【執行緒】）。
unsafe impl Send for GpuReader {}

impl GpuReader {
    /// 【行為】找第一個有 PerformanceStatistics 的 IOAccelerator 節點；找不到回 None。
    pub fn open() -> Option<GpuReader> {
        let key = CFString::new("PerformanceStatistics");
        let accel = services("IOAccelerator").into_iter().find(|a| is_dict(a.property(&key).get()))?;
        let k = CFString::new;
        Some(GpuReader {
            accel,
            key,
            device: k("Device Utilization %"),
            renderer: k("Renderer Utilization %"),
            tiler: k("Tiler Utilization %"),
            in_use: k("In use system memory"),
            alloc: k("Alloc system memory"),
        })
    }

    /// 【行為】讀一次 PerformanceStatistics；屬性讀不到回 None，個別鍵缺少時該項給 0。
    pub fn read(&self) -> Option<GpuStats> {
        let s = self.accel.property(&self.key);
        if !is_dict(s.get()) {
            return None;
        }
        let d = s.get() as CFDictionaryRef;
        let f = |k: &CFString| cf_f64(dict_get_cf(d, k)).unwrap_or(0.0);
        Some(GpuStats {
            device: f(&self.device).clamp(0.0, 100.0) as f32,
            renderer: f(&self.renderer).clamp(0.0, 100.0) as f32,
            tiler: f(&self.tiler).clamp(0.0, 100.0) as f32,
            in_use: f(&self.in_use).max(0.0) as u64,
            alloc: f(&self.alloc).max(0.0) as u64,
        })
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-14 M4 Mac mini 跟 sudo powermetrics 逐秒對照（Metal 運算負載：閒置／一半時間忙／全速，各 10 秒）：
//   GPU 瓦數（IOReport GPU Energy）很準：閒置 0.04～0.08 對 0.04～0.08 W、一半 4.5～4.9 對 4.5～4.9 W、全速 12.2 對 12.2 W。
//   使用率不一樣：一半負載時這裡的 Device Utilization 是 82%，powermetrics 的 GPU HW active residency 約 51%；
//   全速兩邊都約 100%、閒置都在 0～7%。Device Utilization 在部分負載時偏高，原因未驗證。負載程式在 /tmp/osview-scratch/gpuload.swift（暫存）。
// 2026-12-14 第二次三方對照（閒置／1/4／1/2／全速）：IOReport GPUPH 的非 OFF 時間比例跟 powermetrics 幾乎一樣
//   （1/4：24～28 對 26～30%；1/2：46～66 對 45～66%；全速都 100%），Device Utilization 卻是 76～86% 不管 1/4 還是 1/2。
//   所以整體使用率改用 GPUPH（engine.rs、ioreport.rs）。Renderer／Tiler 對 Metal compute 負載幾乎不動（全速時 3～87% 亂跳），
//   它們只算畫圖工作，畫面上已標「只算畫圖」。這裡的 device 只剩讀不到 IOReport 時的備用。
// #endregion
