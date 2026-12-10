//! 取樣結果的資料型別：畫面端只讀這些，不碰任何資料來源。對應 C# 版的 SystemSnapshot.cs、StaticInfo.cs、CpuTopology.cs。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// 可選的取樣頻率（每秒次數），由快到慢；設定畫面依這個順序列出。
pub const ALLOWED_RATES: [u32; 6] = [30, 20, 10, 5, 2, 1];
/// 預設取樣頻率（每秒次數），只在沒有設定檔時用。
pub const DEFAULT_RATE: u32 = 2;
/// 可選的曲線前進速度（倍數），由快到慢；1 倍時曲線涵蓋 60 秒，n 倍時涵蓋 60 ÷ n 秒。
pub const ALLOWED_SPEEDS: [u32; 7] = [30, 20, 10, 5, 4, 2, 1];
/// 預設曲線前進速度（倍數），只在沒有設定檔時用。
pub const DEFAULT_SPEED: u32 = 10;
/// 1 倍速時曲線涵蓋的時間（秒），也是取樣端保留的最長歷史。
pub const MAX_WINDOW_SECONDS: u32 = 60;

/// 【行為】某個取樣頻率下取樣端每條歷史的長度（筆數）：MAX_WINDOW_SECONDS 秒份的取樣再多兩格，
///   讓平滑捲動時左邊緣不會露白。
pub fn history_length_for(samples_per_second: u32) -> usize {
    (MAX_WINDOW_SECONDS * samples_per_second + 2) as usize
}

/// 【行為】某個前進速度下曲線涵蓋的時間（秒）：60 ÷ 倍數，例如 10 倍是 6 秒。
pub fn window_seconds_for(speed: u32) -> f64 {
    MAX_WINDOW_SECONDS as f64 / speed.max(1) as f64
}

/// 歷史曲線的鍵名產生器；取樣端與畫面端共用，避免兩邊各自拼字串對不上。鍵名與 C# 版 HistoryKeys 相同。
pub mod keys {
    /// CPU 整體使用率（%）。
    pub const CPU_TOTAL: &str = "cpu.total";
    /// 記憶體使用率（%）。
    pub const MEMORY_PERCENT: &str = "mem.pct";
    /// NPU 使用率（%）。
    pub const NPU_USAGE: &str = "npu.usage";
    /// NPU 共用記憶體使用量（位元組）。
    pub const NPU_SHARED: &str = "npu.shared";

    /// 某顆核心（依 CpuTopology 的核心編號）的使用率（%）。
    pub fn cpu_core(core: usize) -> String { format!("cpu.core.{core}") }
    /// 某顆磁碟的使用中時間（%）。
    pub fn disk_active(disk: u32) -> String { format!("disk.{disk}.active") }
    /// 某顆磁碟的讀取速率（位元組/秒）。
    pub fn disk_read(disk: u32) -> String { format!("disk.{disk}.read") }
    /// 某顆磁碟的寫入速率（位元組/秒）。
    pub fn disk_write(disk: u32) -> String { format!("disk.{disk}.write") }
    /// 某張網卡的傳送速率（位元組/秒）。
    pub fn nic_send(key: &str) -> String { format!("net.{key}.send") }
    /// 某張網卡的接收速率（位元組/秒）。
    pub fn nic_recv(key: &str) -> String { format!("net.{key}.recv") }
    /// 某張 GPU 的整體使用率（%）。
    pub fn gpu_usage(gpu: u32) -> String { format!("gpu.{gpu}.usage") }
    /// 某張 GPU 某種引擎的使用率（%）。
    pub fn gpu_engine(gpu: u32, engine_type: &str) -> String { format!("gpu.{gpu}.eng.{engine_type}") }
    /// 某張 GPU 的專用記憶體使用量（位元組）。
    pub fn gpu_dedicated(gpu: u32) -> String { format!("gpu.{gpu}.ded") }
    /// 某張 GPU 的共用記憶體使用量（位元組）。
    pub fn gpu_shared(gpu: u32) -> String { format!("gpu.{gpu}.shared") }
}

/// 【職責】某一次取樣的完整系統狀態，加上到這一次為止的歷史曲線；畫面只讀它，不碰任何資料來源。
/// 【生命週期】由 Sampler 每次取樣建一份新的、包成 Arc 發佈；建好後不再修改，可以跨執行緒共用。
/// 【設計備註】歷史放在 history 裡，鍵見 keys 模組；取樣端給的每條長度是 history_length_for(samples_per_second)，
///   索引 0 最舊、最後一格是這一次；還沒取到的舊格是 NaN。畫面依前進速度用 with_view 切出最後一段再畫，
///   所以捲動速度只由前進速度決定、與取樣頻率無關。
#[derive(Clone)]
pub struct Snapshot {
    /// 曲線涵蓋的時間（秒）；取樣端給的是 MAX_WINDOW_SECONDS，經過 with_view 切過的是切的那一段。
    pub window_seconds: f64,
    /// 這份快照產生時的取樣頻率（每秒次數）；畫面用它換算平滑捲動的位移。
    pub samples_per_second: u32,
    /// 這份快照排定的取樣時刻（單調時鐘）；背景取樣時相鄰兩份恰好差一個取樣間隔，
    /// 實際資料可能晚幾十毫秒才發佈。同步取樣（--dump）時是實際取樣時刻。
    pub time: Instant,
    /// 靜態資訊（型號、容量、驅動程式版本等）；細節由背景載入，見 StaticInfo::details。
    pub static_info: Arc<StaticInfo>,
    /// CPU 這一次取樣的狀態。
    pub cpu: CpuSample,
    /// 記憶體這一次取樣的狀態。
    pub memory: MemorySample,
    /// 實體磁碟，依編號排序。
    pub disks: Vec<DiskSample>,
    /// 已連線的實體網路介面卡。
    pub nics: Vec<NicSample>,
    /// GPU，依 DXGI 列舉順序（與工作管理員的 GPU 0、GPU 1 編號一致），不含軟體轉譯器。
    pub gpus: Vec<GpuSample>,
    /// NPU；這台電腦沒有或偵測不到時是 None。
    pub npu: Option<NpuSample>,
    /// 各項指標的歷史曲線，鍵見 keys 模組。查不到的鍵代表該指標不存在。
    pub history: Arc<HashMap<String, Arc<[f32]>>>,
}

impl Snapshot {
    /// 【行為】取一條歷史曲線；不存在時回傳 None。
    pub fn history(&self, key: &str) -> Option<&[f32]> {
        self.history.get(key).map(|h| &h[..])
    }

    /// 【行為】回傳一份複本，history 每條只留最後 window_seconds 秒份的取樣再多兩格（不足的話整條保留），
    ///   window_seconds 設成傳入值；其餘欄位相同。給畫面依前進速度切曲線用。
    pub fn with_view(&self, window_seconds: f64) -> Snapshot {
        let keep = (window_seconds * self.samples_per_second as f64).round() as usize + 2;
        let history = self
            .history
            .iter()
            .map(|(k, v)| {
                let cut: Arc<[f32]> = if v.len() <= keep { v.clone() } else { Arc::from(&v[v.len() - keep..]) };
                (k.clone(), cut)
            })
            .collect();
        Snapshot { window_seconds, history: Arc::new(history), ..self.clone() }
    }
}

/// CPU 一次取樣的狀態（使用率是上次取樣以來的平均）。per_core 與 core_temps 以 CpuTopology 的核心編號為索引；
/// 溫度每秒才更新一次，中間幾次沿用上一筆；讀不到（沒有管理員權限或沒裝 PawnIO）時是 None，不會是 0。
#[derive(Clone, Debug)]
pub struct CpuSample {
    /// 整體使用率（%）。
    pub total: f32,
    /// 各核心使用率（%）。
    pub per_core: Vec<f32>,
    /// 目前速度（GHz），近似值：_Total 頻率 × % Processor Performance。
    pub speed_ghz: f64,
    /// 處理程序數。
    pub processes: u32,
    /// 執行緒數。
    pub threads: u32,
    /// 控制代碼數。
    pub handles: u32,
    /// 開機至今的時間。
    pub uptime: Duration,
    /// 封裝溫度（°C）；沒有封裝感測器時取最熱的核心。
    pub package_temp: Option<f32>,
    /// 各核心溫度（°C）。
    pub core_temps: Vec<Option<f32>>,
}

/// 記憶體一次取樣的狀態（位元組）。in_use 依工作管理員的定義：總量扣掉可用與已修改；cached 是待命加已修改。
#[derive(Clone, Debug)]
pub struct MemorySample {
    pub total: u64,
    pub in_use: u64,
    pub available: u64,
    pub committed: u64,
    pub commit_limit: u64,
    pub cached: u64,
    pub modified: u64,
    pub standby: u64,
    pub free: u64,
    pub paged_pool: u64,
    pub non_paged_pool: u64,
}

impl MemorySample {
    /// 使用率（%），定義同工作管理員：（總量 − 可用）÷ 總量。
    pub fn percent(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (100.0 * (self.total - self.available.min(self.total)) as f64 / self.total as f64) as f32 }
    }
}

/// 一顆實體磁碟一次取樣的狀態。letters 例如「C: D:」；速率單位是位元組/秒。
#[derive(Clone, Debug)]
pub struct DiskSample {
    pub index: u32,
    pub letters: String,
    /// 使用中時間（%）。
    pub active: f32,
    /// 平均回應時間（毫秒）。
    pub avg_response_ms: f64,
    pub read_bps: f64,
    pub write_bps: f64,
}

/// 網路介面卡種類，決定側欄顯示「乙太網路」還是「Wi-Fi」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NicKind {
    /// 有線乙太網路。
    Ethernet,
    /// 無線網路。
    WiFi,
    /// 其他種類。
    Other,
}

/// 一張網路介面卡一次取樣的狀態。key 是 PDH 的執行個體名稱（同一張卡跨次不變，用來接歷史曲線）；
/// 速率單位是位元組/秒；IPv4、IPv6 沒有時是 None。
#[derive(Clone, Debug)]
pub struct NicSample {
    pub key: String,
    /// 介面名稱（例如「乙太網路」）。
    pub name: String,
    /// 介面卡描述（例如「Realtek PCIe 2.5GbE Family Controller」）。
    pub description: String,
    pub kind: NicKind,
    pub send_bps: f64,
    pub recv_bps: f64,
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    /// 連線速度（位元/秒）；不明時是 0。
    pub link_speed: u64,
}

/// 一張 GPU 一次取樣的狀態。usage 是所有引擎中最忙的那個（同工作管理員）；engines 是畫面要顯示的四種引擎，
/// 依偏好順序排好；記憶體單位是位元組；temp 每秒才更新一次，讀不到時是 None。
#[derive(Clone, Debug)]
pub struct GpuSample {
    pub index: u32,
    pub luid: String,
    pub name: String,
    pub usage: f32,
    pub engines: Vec<EngineSample>,
    pub dedicated_used: u64,
    pub shared_used: u64,
    pub temp: Option<f32>,
}

/// GPU 的一種引擎（例如 3D、Copy）在這一次的使用率（%）。engine_type 是 PDH 的原始引擎種類名稱。
#[derive(Clone, Debug)]
pub struct EngineSample {
    pub engine_type: String,
    pub usage: f32,
}

/// NPU 一次取樣的狀態：使用率（%）與共用記憶體使用量（位元組）。
#[derive(Clone, Debug)]
pub struct NpuSample {
    pub luid: String,
    pub name: String,
    pub usage: f32,
    pub shared_used: u64,
}

/// 【職責】CPU 拓撲：型號、插槽、核心（含 P/E 類型與對應的邏輯處理器）、快取。啟動時偵測一次，之後不變。
#[derive(Clone, Debug)]
pub struct CpuTopology {
    pub name: String,
    pub sockets: u32,
    /// 依作業系統順序排列的實體核心。
    pub cores: Vec<CoreInfo>,
    pub logical_processors: u32,
    /// 各層快取總容量（位元組），索引 0 是 L1、1 是 L2、2 是 L3。
    pub cache_bytes_by_level: [u64; 3],
}

impl CpuTopology {
    /// 效能核心數。
    pub fn performance_core_count(&self) -> usize { self.cores.iter().filter(|c| c.is_performance).count() }
    /// 節能核心數。
    pub fn efficient_core_count(&self) -> usize { self.cores.len() - self.performance_core_count() }
}

/// 一顆實體核心。index 是 CpuTopology::cores 裡的位置；efficiency_class 最大者是效能核心。
#[derive(Clone, Debug)]
pub struct CoreInfo {
    pub index: usize,
    pub is_performance: bool,
    pub efficiency_class: u8,
    pub logical_processors: Vec<u32>,
}

/// 【職責】不會隨時間變的系統資訊。快的部分（拓撲、記憶體總量、DXGI 介面卡）建構時就有；
///   慢的 WMI 細節由背景載入後放進 details（OnceLock，只設一次），載入完成前 details.get() 是 None。
/// 【執行緒】可跨執行緒共用；base_ghz 由取樣執行緒寫、畫面讀。
#[derive(Debug)]
pub struct StaticInfo {
    pub cpu: CpuTopology,
    /// 安裝的實體記憶體（位元組）。
    pub installed_memory: u64,
    /// 作業系統可用的記憶體（位元組）。
    pub visible_memory: u64,
    /// GPU（不含軟體轉譯器），依 DXGI 列舉順序。
    pub gpus: Vec<GpuAdapterInfo>,
    /// 所有 DXGI 介面卡的 LUID 鍵（含軟體轉譯器）；GPU 計數器裡有、這裡沒有的 LUID 視為 NPU。
    pub all_dxgi_luids: HashSet<String>,
    /// 虛擬化是否啟用（韌體旗標或 hypervisor 位元）。
    pub virtualization_enabled: bool,
    /// 背景載入的細節。
    pub details: OnceLock<StaticDetails>,
    base_ghz_bits: AtomicU64,
}

impl StaticInfo {
    /// 【行為】建立靜態資訊；base_ghz 起始為 0、details 未載入。
    pub fn new(cpu: CpuTopology, installed_memory: u64, visible_memory: u64, gpus: Vec<GpuAdapterInfo>,
               all_dxgi_luids: HashSet<String>, virtualization_enabled: bool) -> Self {
        Self { cpu, installed_memory, visible_memory, gpus, all_dxgi_luids, virtualization_enabled,
               details: OnceLock::new(), base_ghz_bits: AtomicU64::new(0f64.to_bits()) }
    }

    /// 基本速度（GHz）；取樣到 Processor Frequency 之前是 0。
    pub fn base_ghz(&self) -> f64 { f64::from_bits(self.base_ghz_bits.load(Ordering::Relaxed)) }

    /// 【行為】設定基本速度（GHz）；給取樣端用。
    pub fn set_base_ghz(&self, ghz: f64) { self.base_ghz_bits.store(ghz.to_bits(), Ordering::Relaxed) }

    /// NPU 共用記憶體上限：GPU 共用記憶體的最大值，沒有 GPU 時是可用記憶體的一半。未與工作管理員的 NPU 頁對照驗證。
    pub fn npu_shared_limit(&self) -> u64 {
        self.gpus.iter().map(|g| g.shared_total).max().unwrap_or(self.visible_memory / 2)
    }

    /// 【行為】LUID 轉成 PDH 執行個體名稱裡的寫法，例如「luid_0x00000000_0x000167E2」。
    pub fn luid_key(high: i32, low: u32) -> String { format!("luid_0x{:08X}_0x{:08X}", high as u32, low) }
}

/// 背景載入的 WMI 細節。
#[derive(Clone, Debug, Default)]
pub struct StaticDetails {
    pub memory: Option<MemoryDetails>,
    /// 依磁碟編號。
    pub disks: HashMap<u32, DiskDetails>,
    /// 依裝置名稱（GPU 名稱、NPU 名稱）。
    pub drivers: HashMap<String, DriverDetails>,
    pub npu_name: Option<String>,
}

/// 一張 GPU 介面卡的靜態資訊；記憶體單位是位元組。
#[derive(Clone, Debug)]
pub struct GpuAdapterInfo {
    pub index: u32,
    pub luid: String,
    pub name: String,
    pub dedicated_total: u64,
    pub shared_total: u64,
}

/// 記憶體模組細節。memory_type 例如「DDR5」，form_factor 例如「DIMM」；hardware_reserved 單位是位元組。
#[derive(Clone, Debug)]
pub struct MemoryDetails {
    pub memory_type: Option<String>,
    pub speed_mts: Option<u32>,
    pub slots_used: Option<u32>,
    pub slots_total: Option<u32>,
    pub form_factor: Option<String>,
    pub hardware_reserved: u64,
}

/// 一顆磁碟的細節。disk_type 例如「SSD (NVMe)」；容量單位是位元組。
#[derive(Clone, Debug)]
pub struct DiskDetails {
    pub index: u32,
    pub model: Option<String>,
    pub size: Option<u64>,
    pub disk_type: String,
    pub formatted: Option<u64>,
    pub is_system: bool,
    pub has_page_file: bool,
}

/// 驅動程式細節。date 是「2025/10/9」這種已格式化的日期字串；location 例如「PCI 匯流排 2，裝置 0，函數 0」。
#[derive(Clone, Debug)]
pub struct DriverDetails {
    pub version: Option<String>,
    pub date: Option<String>,
    pub location: Option<String>,
}
