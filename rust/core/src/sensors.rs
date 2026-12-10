//! 溫度感測：CPU 溫度走 PawnIO 讀 Intel MSR，NVIDIA GPU 溫度走 NVML。取代 C# 版的 LibreHardwareMonitor。
//! 取樣執行緒只讀最近一次的結果（TempHub::latest），實際讀取在獨立的溫度執行緒上每秒一次。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::nvml::Nvml;
use crate::pawnio::{is_elevated, PawnIo};
use crate::snapshot::CpuTopology;

/// IA32_THERM_STATUS：bit 31 讀值有效，bits 22:16 是低於 TjMax 的度數。
const MSR_IA32_THERM_STATUS: u32 = 0x19C;
/// MSR_TEMPERATURE_TARGET：bits 23:16 是 TjMax。
const MSR_TEMPERATURE_TARGET: u32 = 0x1A2;
/// IA32_PACKAGE_THERM_STATUS：格式同 IA32_THERM_STATUS，代表整個封裝。
const MSR_IA32_PACKAGE_THERM_STATUS: u32 = 0x1B1;
/// 讀不到 TjMax 時的保守預設值（LHM 同樣用 100）。
const DEFAULT_TJMAX: u32 = 100;

/// 一次溫度讀取的結果；建好後不再修改，可跨執行緒共用。cores 以 CpuTopology 的核心編號為索引；讀不到的是 None，不會是 0。
#[derive(Clone, Debug, Default)]
pub(crate) struct TempReadings {
    /// 封裝溫度；沒有封裝 MSR 時取最熱的核心；全都讀不到是 None。
    pub package: Option<f32>,
    /// 各核心溫度。
    pub cores: Vec<Option<f32>>,
    /// NVIDIA GPU 溫度，鍵是裝置名稱轉小寫。
    pub gpus: HashMap<String, f32>,
}

impl TempReadings {
    /// 【行為】依 GPU 名稱（不分大小寫、去頭尾空白）查溫度；查不到回傳 None。
    pub fn gpu_temp(&self, name: &str) -> Option<f32> {
        self.gpus.get(&name.trim().to_lowercase()).copied()
    }
}

/// 單顆核心的 MSR 原始讀值（探測輸出與除錯用）。
#[derive(Clone, Debug)]
pub(crate) struct CoreMsr {
    /// 核心編號（CpuTopology 順序）。
    pub core: usize,
    /// 讀 MSR 所用的邏輯處理器。
    pub lp: u32,
    /// MSR_TEMPERATURE_TARGET 原始值；讀不到是 None。
    pub target_raw: Option<u64>,
    /// 採用的 TjMax（讀不到用 100）。
    pub tjmax: u32,
    /// IA32_THERM_STATUS 原始值；讀不到是 None。
    pub status_raw: Option<u64>,
    /// 數位讀值（低於 TjMax 的度數）；bit 31 無效或讀不到是 None。
    pub readout: Option<u32>,
}

impl CoreMsr {
    fn temp(&self) -> Option<f32> {
        valid_temp(self.readout.map(|r| self.tjmax as f32 - r as f32))
    }
}

/// CPU 的 MSR 原始讀值：每顆核心與封裝。
#[derive(Clone, Debug)]
pub(crate) struct CpuMsrReport {
    pub cores: Vec<CoreMsr>,
    /// IA32_PACKAGE_THERM_STATUS 原始值。
    pub package_raw: Option<u64>,
    /// 封裝的數位讀值。
    pub package_readout: Option<u32>,
    /// 封裝所用的 TjMax（第一顆核心的）。
    pub package_tjmax: u32,
}

fn valid_temp(t: Option<f32>) -> Option<f32> {
    t.filter(|&v| v > 0.0 && v <= 150.0)
}

fn readout_of(raw: Option<u64>) -> Option<u32> {
    let r = raw?;
    (r & 0x8000_0000 != 0).then_some(((r >> 16) & 0x7F) as u32)
}

/// CPU 廠商是不是 Intel（CPUID 第 0 項的廠商字串）；IntelMSR 模組只適用 Intel。
fn is_intel_cpu() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let r = std::arch::x86_64::__cpuid(0);
        let mut v = Vec::new();
        v.extend_from_slice(&r.ebx.to_le_bytes());
        v.extend_from_slice(&r.edx.to_le_bytes());
        v.extend_from_slice(&r.ecx.to_le_bytes());
        v == b"GenuineIntel"
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// 【職責】實際讀溫度的資料來源：PawnIO（CPU）與 NVML（NVIDIA GPU）。各自獨立，一個失敗不影響另一個。
/// 【生命週期】由 TempHub::open 建立；drop 時釋放 PawnIO 與 NVML。
/// 【執行緒】只由溫度執行緒（或 sample_once 的呼叫端，透過 TempHub 的鎖）使用。
pub(crate) struct TempSource {
    pawn: Option<PawnIo>,
    /// PawnIO 打不開的原因（沒提權、沒裝、非 Intel…）；成功時是 None。
    pub pawn_error: Option<String>,
    nvml: Option<Nvml>,
    /// NVML 初始化失敗的原因；成功時是 None。
    pub nvml_error: Option<String>,
    topo: CpuTopology,
    /// 各核心的 TjMax，open 時讀一次（TjMax 不會變）。
    tjmax: Vec<u32>,
    /// 各核心用來讀 MSR 的邏輯處理器（該核心的第一個）；沒有邏輯處理器的核心是 None。
    lps: Vec<Option<u32>>,
}

impl TempSource {
    /// 【行為】依序嘗試開 PawnIO（需提權、需 Intel CPU）與 NVML；失敗只記原因，不丟錯。成功開啟 PawnIO 時會讀各核心的 TjMax。
    pub fn open(topo: &CpuTopology) -> TempSource {
        let lps: Vec<Option<u32>> = topo.cores.iter().map(|c| c.logical_processors.first().copied()).collect();
        let (pawn, pawn_error) = if !is_elevated() {
            (None, Some("未以系統管理員身分執行".to_string()))
        } else if !is_intel_cpu() {
            (None, Some("非 Intel CPU（IntelMSR 模組不適用）".to_string()))
        } else {
            match PawnIo::open() {
                Ok(p) => (Some(p), None),
                Err(e) => (None, Some(e)),
            }
        };
        let (nvml, nvml_error) = match Nvml::init() {
            Ok(n) => (Some(n), None),
            Err(e) => (None, Some(e)),
        };
        let tjmax = match &pawn {
            Some(p) => lps
                .iter()
                .map(|lp| {
                    lp.and_then(|lp| p.read_msr_on(lp, MSR_TEMPERATURE_TARGET))
                        .map(|v| ((v >> 16) & 0xFF) as u32)
                        .filter(|&t| t > 0)
                        .unwrap_or(DEFAULT_TJMAX)
                })
                .collect(),
            None => vec![DEFAULT_TJMAX; lps.len()],
        };
        TempSource { pawn, pawn_error, nvml, nvml_error, topo: topo.clone(), tjmax, lps }
    }

    /// 【行為】讀一次所有核心與封裝的 MSR 原始值；PawnIO 沒開時回傳 None。
    pub fn read_msr_report(&self) -> Option<CpuMsrReport> {
        let p = self.pawn.as_ref()?;
        let cores = (0..self.topo.cores.len())
            .map(|i| {
                let lp = self.lps[i];
                let status_raw = lp.and_then(|lp| p.read_msr_on(lp, MSR_IA32_THERM_STATUS));
                let target_raw = lp.and_then(|lp| p.read_msr_on(lp, MSR_TEMPERATURE_TARGET));
                CoreMsr { core: i, lp: lp.unwrap_or(0), target_raw, tjmax: self.tjmax[i], status_raw, readout: readout_of(status_raw) }
            })
            .collect();
        let package_raw = self.lps.first().copied().flatten().and_then(|lp| p.read_msr_on(lp, MSR_IA32_PACKAGE_THERM_STATUS));
        Some(CpuMsrReport {
            cores,
            package_raw,
            package_readout: readout_of(package_raw),
            package_tjmax: self.tjmax.first().copied().unwrap_or(DEFAULT_TJMAX),
        })
    }

    /// NVML 偵測到的 GPU 名稱與目前溫度（探測輸出用）。
    pub fn nvml_report(&self) -> Option<(Vec<String>, HashMap<String, f32>)> {
        self.nvml.as_ref().map(|n| (n.device_names(), n.temperatures()))
    }

    /// 【行為】讀一次所有溫度：核心與封裝（有 PawnIO 時）、GPU（有 NVML 時）。
    ///   封裝 MSR 無效時退而用最熱的核心；數值不在 (0, 150] 的視為無效。
    pub fn read(&self) -> TempReadings {
        let mut cores = vec![None; self.topo.cores.len()];
        let mut package = None;
        if let Some(rep) = self.read_msr_report() {
            for c in &rep.cores {
                cores[c.core] = c.temp();
            }
            package = valid_temp(rep.package_readout.map(|r| rep.package_tjmax as f32 - r as f32));
            if package.is_none() {
                package = cores.iter().flatten().copied().fold(None, |m: Option<f32>, v| Some(m.map_or(v, |m| m.max(v))));
            }
        }
        let gpus = self.nvml.as_ref().map(|n| n.temperatures()).unwrap_or_default();
        TempReadings { package, cores, gpus }
    }
}

/// 【職責】溫度的共用中心：持有資料來源、最近一次的讀值與更新時間。溫度執行緒寫、取樣執行緒讀。
/// 【生命週期】Sampler 建一個，隨 Sampler 存在；open 之前 latest 是 None（溫度顯示「—」）。
/// 【執行緒】所有方法可從任何執行緒呼叫；open 與 refresh 共用同一把鎖（讀 MSR 要改執行緒親和性，不能兩條執行緒同時進行）。
pub(crate) struct TempHub {
    source: Mutex<Option<TempSource>>,
    latest: Mutex<Option<Arc<TempReadings>>>,
    updated: Mutex<Option<Instant>>,
}

impl TempHub {
    /// 建立空的中心（尚未開啟任何資料來源）。
    pub fn new() -> TempHub {
        TempHub { source: Mutex::new(None), latest: Mutex::new(None), updated: Mutex::new(None) }
    }

    /// 【行為】開啟資料來源（可能較慢，要載入驅動模組）；已經開過就不做事。
    pub fn open(&self, topo: &CpuTopology) {
        let mut g = self.source.lock().unwrap();
        if g.is_none() {
            *g = Some(TempSource::open(topo));
        }
    }

    /// 【行為】讀一次溫度並更新 latest 與更新時間；資料來源還沒開就什麼都不做。
    pub fn refresh(&self) {
        let readings = {
            let g = self.source.lock().unwrap();
            let Some(src) = g.as_ref() else { return };
            src.read()
        };
        *self.latest.lock().unwrap() = Some(Arc::new(readings));
        *self.updated.lock().unwrap() = Some(Instant::now());
    }

    /// 最近一次的讀值；還沒讀過是 None。
    pub fn latest(&self) -> Option<Arc<TempReadings>> {
        self.latest.lock().unwrap().clone()
    }

    /// 距離上次更新過了多久；從沒更新過是 None。
    pub fn age(&self) -> Option<Duration> {
        self.updated.lock().unwrap().map(|t| t.elapsed())
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 C# 版溫度來自 LHM 0.9.6，它只走 PawnIO 讀 MSR；LHM 以「P-Core #n」「E-Core #n」命名感測器、n 依核心順序遞增，
//   這裡直接用 CpuTopology 的核心（每核第一個邏輯處理器）讀，不需要靠名稱對應。
// 2026-12-10 對照基準（C# 管理員探測 probe-admin.txt）：P 核 44～52 °C、E 核 40～42 °C、封裝 52、TjMax 105。
//   MSR 位元與 TjMax 規則已對照 LHM IntelCpu.cs；本機（未提權）無法實測 PawnIO 路徑，需 Jesse 以管理員跑 examples/probe.rs 比對。
// 2026-12-10 數值 v <= 0 或 v > 150 視為無效（沿用 C# ReadTemps 的過濾）；封裝 MSR 無效時退而用最熱的核心。
// 2026-12-10 C# 版 LHM 一次更新約 115 ms，所以才獨立執行緒每秒更新；PawnIO 讀 18 顆核心 × 2 次 MSR 的耗時未實測。
// #endregion
