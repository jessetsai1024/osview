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
