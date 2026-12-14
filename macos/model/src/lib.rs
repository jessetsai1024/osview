//! OSView Mac 版的資料模型：取樣結果（Snapshot）的型別與歷史曲線的鍵名。取樣層（osview-core）產生它、
//! 繪圖層（osview-render）只讀它。從 Windows Rust 版的 snapshot.rs 移植，欄位改成 Mac（Apple Silicon）讀得到的東西。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 可選的取樣頻率（每秒次數），由快到慢；設定畫面依這個順序列出。
/// 2026-12-14 Jesse 拿掉 30、20（Windows 版仍有）；舊設定檔存著 30 或 20 時會改回 DEFAULT_RATE。
pub const ALLOWED_RATES: [u32; 4] = [10, 5, 2, 1];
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

/// 歷史曲線的鍵名；取樣端與畫面端共用，避免兩邊各自拼字串對不上。
pub mod keys {
    /// CPU 整體使用率（%）。
    pub const CPU_TOTAL: &str = "cpu.total";
    /// 效能核心叢集平均時脈（MHz）。
    pub const CPU_P_FREQ: &str = "cpu.pfreq";
    /// 節能核心叢集平均時脈（MHz）。
    pub const CPU_E_FREQ: &str = "cpu.efreq";
    /// 記憶體使用率（%，已使用 ÷ 總量）。
    pub const MEMORY_PERCENT: &str = "mem.pct";
    /// 記憶體壓力（0～100，畫面用；見 MemorySample::pressure_percent）。
    pub const MEMORY_PRESSURE: &str = "mem.pressure";
    /// 記憶體壓縮速率（位元組/秒）。
    pub const MEMORY_COMPRESS: &str = "mem.compress";
    /// 記憶體解壓縮速率（位元組/秒）。
    pub const MEMORY_DECOMPRESS: &str = "mem.decompress";
    /// 寫到置換空間的速率（位元組/秒）。
    pub const MEMORY_SWAPOUT: &str = "mem.swapout";
    /// 從置換空間讀回的速率（位元組/秒）。
    pub const MEMORY_SWAPIN: &str = "mem.swapin";
    /// GPU 整體使用率（%，Device Utilization）。
    pub const GPU_USAGE: &str = "gpu.usage";
    /// GPU 繪製（Renderer）使用率（%）。
    pub const GPU_RENDERER: &str = "gpu.renderer";
    /// GPU Tiler（切塊處理）使用率（%）。
    pub const GPU_TILER: &str = "gpu.tiler";
    /// GPU 平均時脈（MHz）。
    pub const GPU_FREQ: &str = "gpu.freq";
    /// GPU 使用中記憶體（位元組）。
    pub const GPU_MEMORY: &str = "gpu.mem";
    /// Neural Engine 活動量（每秒中斷次數或活動時間 %，依 AneSample::source）。
    pub const ANE_ACTIVITY: &str = "ane.activity";
    /// 整機功耗（瓦）。
    pub const POWER_SYSTEM: &str = "power.system";
    /// CPU 功耗（瓦，SMC 估計值）。
    pub const POWER_CPU: &str = "power.cpu";
    /// GPU 功耗（瓦）。
    pub const POWER_GPU: &str = "power.gpu";
    /// 效能核心平均溫度（°C）。
    pub const TEMP_P: &str = "temp.p";
    /// 節能核心平均溫度（°C）。
    pub const TEMP_E: &str = "temp.e";
    /// GPU 平均溫度（°C）。
    pub const TEMP_GPU: &str = "temp.gpu";
    /// 風扇轉速（rpm，第一顆風扇）。
    pub const FAN: &str = "fan";
    /// 電池電量（%）。
    pub const BATTERY_PERCENT: &str = "battery.pct";
    /// 電池充電功率（瓦；沒在充電時 0）。
    pub const BATTERY_CHARGE: &str = "battery.charge";
    /// 電池放電功率（瓦；沒在放電時 0）。
    pub const BATTERY_DRAIN: &str = "battery.drain";
    /// 媒體引擎：硬體影片編碼器（AVE）有在讀寫記憶體的時間比例（%）。
    pub const MEDIA_ENCODE: &str = "media.encode";
    /// 媒體引擎：硬體影片解碼器（AVD）的時間比例（%）。
    pub const MEDIA_DECODE: &str = "media.decode";
    /// 媒體引擎：縮放／格式轉換器（MSR）的時間比例（%）。
    pub const MEDIA_SCALER: &str = "media.scaler";
    /// 各 USB-C 埠對外供電合計（瓦；沒有電池資料的機型沒有這條）。
    pub const PORTS_OUT: &str = "ports.out";
    /// 讀得到的行程 CPU 能耗合計（瓦）。
    pub const APPS_ENERGY: &str = "apps.energy";
    /// DRAM 讀寫總頻寬（GB/s）。
    pub const BW_TOTAL: &str = "bw.total";
    /// DRAM 讀取頻寬（GB/s）。
    pub const BW_READ: &str = "bw.read";
    /// DRAM 寫入頻寬（GB/s）。
    pub const BW_WRITE: &str = "bw.write";

    /// 某顆核心（依 CpuTopology 的核心編號）的使用率（%）。
    pub fn cpu_core(core: usize) -> String { format!("cpu.core.{core}") }
    /// 某顆磁碟的使用中時間（%）。
    pub fn disk_active(disk: u32) -> String { format!("disk.{disk}.active") }
    /// 某顆磁碟的讀取速率（位元組/秒）。
    pub fn disk_read(disk: u32) -> String { format!("disk.{disk}.read") }
    /// 某顆磁碟的寫入速率（位元組/秒）。
    pub fn disk_write(disk: u32) -> String { format!("disk.{disk}.write") }
    /// 某張網卡（BSD 名稱，例如 en0）的傳送速率（位元組/秒）。
    pub fn nic_send(key: &str) -> String { format!("net.{key}.send") }
    /// 某張網卡的接收速率（位元組/秒）。
    pub fn nic_recv(key: &str) -> String { format!("net.{key}.recv") }
    /// 某個單元（PMP 單元名，例如 EACC0、AGX）的記憶體頻寬（GB/s）。
    pub fn bw_unit(name: &str) -> String { format!("bw.unit.{name}") }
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
    /// 這份快照排定的取樣時刻（單調時鐘）；背景取樣時相鄰兩份恰好差一個取樣間隔。同步取樣（--dump）時是實際取樣時刻。
    pub time: Instant,
    /// 靜態資訊（晶片、型號、容量等）。
    pub static_info: Arc<StaticInfo>,
    /// CPU 這一次取樣的狀態。
    pub cpu: CpuSample,
    /// 記憶體這一次取樣的狀態。
    pub memory: MemorySample,
    /// 實體磁碟，依編號排序（通常只有內建 SSD 一顆）。
    pub disks: Vec<DiskSample>,
    /// 已連線的實體網路介面（有線或 Wi-Fi），依 BSD 名稱排序。
    pub nics: Vec<NicSample>,
    /// GPU（Apple 晶片只有一顆內建 GPU）；讀不到 IOAccelerator 時是 None。
    pub gpu: Option<GpuSample>,
    /// Neural Engine；中斷計數與記憶體頻寬取樣都讀不到時是 None。
    pub ane: Option<AneSample>,
    /// 功耗、風扇與散熱。
    pub power: PowerSample,
    /// 電池；沒有電池的機型（Mac mini、iMac、Mac Studio）是 None。
    pub battery: Option<BatterySample>,
    /// 記憶體頻寬；讀不到 PMP 時是 None。每秒更新一次。
    pub bandwidth: Option<BandwidthSample>,
    /// 各 App 的資源用量；還沒有兩次讀值時是 None。每秒更新一次。
    pub apps: Option<AppsSample>,
    /// 正在阻止睡眠的 App（電源斷言）；沒有時是空的。每秒更新一次。
    pub sleep_blockers: Vec<SleepBlocker>,
    /// 麥克風、播放聲音與相機的使用狀況；感測器還沒讀過時是 None。每秒更新一次。
    pub av: Option<AvUsage>,
    /// 多久沒有人碰鍵盤、滑鼠或觸控板（秒）；讀不到時 None。每秒更新一次。
    pub idle_seconds: Option<f64>,
    /// Time Machine 狀態；沒設定 Time Machine 或讀不到時 None。備份狀態約每 5 秒更新，上次備份時間約每分鐘。
    pub time_machine: Option<TimeMachineInfo>,
    /// 實體連接埠（USB-C、MagSafe 等），依種類與編號排序；讀不到時是空的。每秒更新一次。
    pub ports: Vec<PortInfo>,
    /// 已連線的藍牙裝置與電量；還沒讀過或讀不到時 None，沒有已連線裝置時是空的。約每 15 秒更新一次。
    pub bluetooth: Option<Vec<BluetoothDevice>>,
    /// 媒體引擎（硬體影片編解碼）；讀不到 PMP 時 None。每秒更新一次。
    pub media: Option<MediaSample>,
    /// 螢幕，主螢幕排第一；讀不到時是空的。清單約每 15 秒更新、亮度每秒更新。
    pub displays: Vec<DisplayInfo>,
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

/// CPU 一次取樣的狀態。使用率是上次取樣以來的平均；per_core 與 core_mhz 以 CpuTopology 的核心編號為索引。
/// 時脈來自 IOReport 的時脈檔位停留時間（私有介面），讀不到時是 None；溫度與功耗由每秒一次的感測器執行緒提供，
/// 中間幾次沿用上一筆，讀不到時是 None，不會是 0。
#[derive(Clone, Debug)]
pub struct CpuSample {
    /// 整體使用率（%）。
    pub total: f32,
    /// 各核心使用率（%）。
    pub per_core: Vec<f32>,
    /// 各核心這段時間的平均時脈（MHz；只算忙碌的時間，閒置的核心是 0）；讀不到時整個是 None。
    pub core_mhz: Option<Vec<f32>>,
    /// 效能核心叢集平均時脈（MHz）。
    pub p_cluster_mhz: Option<f32>,
    /// 節能核心叢集平均時脈（MHz）。
    pub e_cluster_mhz: Option<f32>,
    /// 處理程序數。
    pub processes: u32,
    /// 執行緒數；讀不到時是 None。
    pub threads: Option<u32>,
    /// 平均負載（1、5、15 分鐘）。
    pub load_avg: [f64; 3],
    /// 開機至今的時間。
    pub uptime: Duration,
    /// 效能核心溫度（所有效能核心感測器的平均與最高，°C）。
    pub p_temp: Option<TempPair>,
    /// 節能核心溫度（平均與最高，°C）。
    pub e_temp: Option<TempPair>,
    /// CPU 功耗（瓦）；SMC 的 PHPS 大於 0 時用它（M5 用忙迴圈校正過），讀到 0 或沒有時改用 PHPC（M4 用的，會跟著負載動）。
    pub power_w: Option<f32>,
    /// power_w 讀的 SMC 鍵名（"PHPS" 或 "PHPC"）；讀不到時 None。
    pub power_key: Option<&'static str>,
    /// 正在降頻時是最近 15 秒效能核心叢集平均時脈 ÷ 上限（例如 0.93）；效能核心沒在忙、時脈在上限 97% 以上
    /// （已經在降頻時是 98%，有遲滯）、
    /// 或剛開始取樣資料不夠時 None。
    pub throttle: Option<f32>,
}

/// 一組感測器的平均與最高溫度（°C）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempPair {
    /// 平均。
    pub avg: f32,
    /// 最高。
    pub max: f32,
}

/// 記憶體壓力等級（macOS 的 kern.memorystatus_vm_pressure_level）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryPressure {
    /// 正常（綠）。
    Normal,
    /// 警告（黃）。
    Warning,
    /// 嚴重（紅）。
    Critical,
}

/// 記憶體一次取樣的狀態（位元組），分類與「活動監視器」相同：
/// 已使用 = App 記憶體 + 系統鎖定 + 壓縮；快取檔案另計、不算已使用。
#[derive(Clone, Debug)]
pub struct MemorySample {
    /// 實體記憶體總量。
    pub total: u64,
    /// App 記憶體（匿名頁扣掉可清除的部分）。
    pub app: u64,
    /// 系統鎖定（wired）。
    pub wired: u64,
    /// 壓縮器佔用的實體記憶體。
    pub compressed: u64,
    /// 快取檔案（檔案頁加可清除的部分）。
    pub cached_files: u64,
    /// 完全沒用到的記憶體。
    pub free: u64,
    /// 置換空間已使用量。
    pub swap_used: u64,
    /// 置換空間總量（macOS 動態配置，沒在用時常是 0）。
    pub swap_total: u64,
    /// 記憶體壓力等級。
    pub pressure: MemoryPressure,
    /// 壓縮速率（位元組/秒，上次取樣以來）；第一次取樣是 0。
    pub compress_bps: f64,
    /// 解壓縮速率（位元組/秒）。
    pub decompress_bps: f64,
    /// 寫到置換空間（swap out）的速率（位元組/秒）。
    pub swapout_bps: f64,
    /// 從置換空間讀回（swap in）的速率（位元組/秒）。
    pub swapin_bps: f64,
}

impl MemorySample {
    /// 已使用：App 記憶體 + 系統鎖定 + 壓縮（同活動監視器）。
    pub fn used(&self) -> u64 { self.app + self.wired + self.compressed }

    /// 使用率（%）：已使用 ÷ 總量。
    pub fn percent(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (100.0 * self.used().min(self.total) as f64 / self.total as f64) as f32 }
    }

    /// 記憶體壓力換成 0～100 給曲線用：正常 = 已使用比例的一半（最多 50）、警告 70、嚴重 95。
    /// 活動監視器的壓力曲線是 Apple 私有公式，這裡只是近似，讓曲線的高低跟顏色一致。
    pub fn pressure_percent(&self) -> f32 {
        match self.pressure {
            MemoryPressure::Normal => (self.percent() / 2.0).min(50.0),
            MemoryPressure::Warning => 70.0,
            MemoryPressure::Critical => 95.0,
        }
    }
}

/// 一顆實體磁碟一次取樣的狀態。速率單位是位元組/秒。
#[derive(Clone, Debug)]
pub struct DiskSample {
    /// 磁碟編號（同 diskutil 的 disk0 的 0）。
    pub index: u32,
    /// 型號，例如「APPLE SSD AP0512Z」；讀不到時是空字串。
    pub model: String,
    /// 使用中時間（%）：讀寫累計時間的增量 ÷ 經過時間，超過 100 截在 100。
    pub active: f32,
    /// 平均回應時間（毫秒）：讀寫累計時間增量 ÷ 讀寫次數增量；這段時間沒有讀寫時是 0。
    pub avg_response_ms: f64,
    /// 讀取速率。
    pub read_bps: f64,
    /// 寫入速率。
    pub write_bps: f64,
    /// 容量（位元組，整顆磁碟）。
    pub capacity: u64,
    /// 這顆磁碟上已掛載的磁區合計已使用量（位元組）：APFS 容器算一次（不管裡面有幾個磁區），其他格式每個磁區各算。
    ///   沒有任何已掛載的磁區時是 None。
    pub volume_used: Option<u64>,
    /// 同上的合計可用量（位元組）；沒有任何已掛載的磁區時是 None。
    pub volume_free: Option<u64>,
    /// 是不是內建磁碟。
    pub internal: bool,
    /// SSD 溫度（°C，SMC 的 TH0x）；只有內建磁碟有，讀不到時是 None。
    pub temp: Option<f32>,
    /// NVMe SMART 健康資料；只有內建磁碟有（約每分鐘更新），讀不到時是 None。
    pub smart: Option<SmartInfo>,
}

/// 內建 SSD 的 NVMe SMART 健康資料（IONVMeSMARTInterface，不需權限）。
#[derive(Clone, Debug, PartialEq)]
pub struct SmartInfo {
    /// 嚴重警告位元（0 是沒事；非 0 代表備用空間不足、溫度異常、可靠度下降或唯讀等）。
    pub critical_warning: u8,
    /// 溫度（°C，SMART 自己回報的；跟 SMC 的 TH0x 可能略有不同）。
    pub temp_c: Option<f32>,
    /// 剩餘備用空間（%）。
    pub available_spare: u8,
    /// 備用空間的警告門檻（%）。
    pub spare_threshold: u8,
    /// 已用壽命（%，廠商估計，可能超過 100）。
    pub percent_used: u8,
    /// 開機以來累計讀取（位元組，SMART 的資料單位 × 512000）。
    pub bytes_read: u64,
    /// 累計寫入（位元組）。
    pub bytes_written: u64,
    /// 開機次數。
    pub power_cycles: u64,
    /// 通電時數。
    pub power_on_hours: u64,
    /// 不正常關機次數。
    pub unsafe_shutdowns: u64,
    /// 媒體與資料完整性錯誤次數。
    pub media_errors: u64,
    /// 錯誤紀錄筆數。
    pub error_log_entries: u64,
}

/// 網路介面種類，決定側欄顯示「乙太網路」還是「Wi-Fi」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NicKind {
    /// 有線乙太網路。
    Ethernet,
    /// 無線網路。
    WiFi,
    /// iPhone／iPad 用 USB 分享的網路（系統設定裡的「iPhone USB」）。
    Hotspot,
    /// 其他種類。
    Other,
}

/// 一張網路介面一次取樣的狀態。key 是 BSD 名稱（例如 en0，跨次不變，用來接歷史曲線）；
/// 速率單位是位元組/秒；IPv4、IPv6 沒有時是 None。
#[derive(Clone, Debug)]
pub struct NicSample {
    /// BSD 名稱，例如 en0。
    pub key: String,
    /// 顯示名稱（系統設定裡的名稱，例如「乙太網路」）。
    pub name: String,
    /// 種類。
    pub kind: NicKind,
    /// 傳送速率。
    pub send_bps: f64,
    /// 接收速率。
    pub recv_bps: f64,
    /// IPv4 位址。
    pub ipv4: Option<String>,
    /// IPv6 位址（優先非 link-local 的）。
    pub ipv6: Option<String>,
    /// 連線速度（位元/秒）；不明時是 0。
    pub link_speed: u64,
    /// 硬體位址（MAC），例如「a1:b2:c3:d4:e5:f6」。
    pub mac: String,
    /// Wi-Fi 連線狀態（只有 Wi-Fi 介面、而且連著網路時有；感測器執行緒每秒更新）。
    pub wifi: Option<WifiInfo>,
    /// 錯誤封包的累計數（介面啟用以來）。
    pub errors: NicErrors,
    /// 最近 60 秒內錯誤計數有沒有變多（畫面用警告色提示）。
    pub errors_recent: bool,
}

/// 一張網卡的錯誤封包累計數（if_data64，介面啟用以來）。一直增加通常代表網路線、接頭或 Wi-Fi 訊號有問題。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NicErrors {
    /// 收到但內容壞掉的封包數。
    pub in_errors: u64,
    /// 送不出去的封包數。
    pub out_errors: u64,
    /// 收進來就被丟掉的封包數（介面佇列滿了）。
    pub in_drops: u64,
    /// 碰撞次數（全雙工的現代網路通常永遠是 0）。
    pub collisions: u64,
}

impl NicErrors {
    /// 四種錯誤加起來。
    pub fn total(&self) -> u64 {
        self.in_errors + self.out_errors + self.in_drops + self.collisions
    }
}

/// Wi-Fi 連線狀態（CoreWLAN）。網路名稱要定位權限，讀不到，所以沒有這個欄位。
#[derive(Clone, Debug, PartialEq)]
pub struct WifiInfo {
    /// 介面名稱，例如 en0。
    pub interface: String,
    /// 訊號強度（dBm，越接近 0 越強）。
    pub rssi_dbm: i32,
    /// 雜訊（dBm）；讀不到時 None。
    pub noise_dbm: Option<i32>,
    /// 協商的傳輸速率（Mbps）；讀不到時 None。
    pub tx_rate_mbps: Option<f32>,
    /// 頻道。
    pub channel: u32,
    /// 頻段：2.4 GHz、5 GHz、6 GHz。
    pub band: String,
    /// 頻道寬度（MHz）；讀不到時 None。
    pub width_mhz: Option<u32>,
    /// 標準，例如「Wi-Fi 6（802.11ax）」。
    pub standard: String,
    /// 安全性，例如「WPA2 個人」。
    pub security: String,
    /// 發射功率（mW）；讀不到時 None。
    pub tx_power_mw: Option<u32>,
}

impl WifiInfo {
    /// 訊噪比（dB）；讀不到雜訊時 None。
    pub fn snr_db(&self) -> Option<i32> { self.noise_dbm.map(|n| self.rssi_dbm - n) }

    /// 訊號品質的白話：-50 dBm 以上極佳、-60 良好、-70 普通，再低微弱。
    pub fn quality(&self) -> &'static str {
        match self.rssi_dbm { r if r >= -50 => "極佳", r if r >= -60 => "良好", r if r >= -70 => "普通", _ => "微弱" }
    }
}

/// GPU 一次取樣的狀態。整體使用率與時脈來自 IOReport（私有）；繪製、Tiler 與記憶體來自 IOAccelerator 的
/// PerformanceStatistics（不需權限）；溫度由感測器執行緒每秒更新。
#[derive(Clone, Debug)]
pub struct GpuSample {
    /// 整體使用率（%）：GPU 有在工作的時間比例（IOReport GPUPH，算法同 powermetrics）；讀不到 IOReport 時是 Device Utilization。
    ///   部分負載時 Device Utilization 會偏高很多（一半負載顯示約 80%），所以不用它當主要數字。
    pub usage: f32,
    /// 繪製使用率（%，Renderer Utilization）：只算畫圖的工作，運算工作（例如 AI、Metal compute）幾乎不會反映在這裡。
    pub renderer: f32,
    /// Tiler 使用率（%，Tiler Utilization）：同上，只算畫圖的工作。
    pub tiler: f32,
    /// 使用中記憶體（位元組，In use system memory）。
    pub memory_used: u64,
    /// 已配置記憶體（位元組，Alloc system memory）。
    pub memory_alloc: u64,
    /// 平均時脈（MHz，只算有開的時間）；讀不到時是 None。
    pub mhz: Option<f32>,
    /// 功耗（瓦，IOReport 的 GPU Energy）；讀不到時是 None。
    pub power_w: Option<f32>,
    /// 溫度（平均與最高，°C）。
    pub temp: Option<TempPair>,
}

/// Neural Engine 活動量的資料來源；不同晶片拿得到的不一樣，數字的意義與大小也不同，不能互相比較。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AneSource {
    /// IOReport「ane 0」的中斷次數：閒置 0，跑 AI 時每秒數百到上千。只在讀不到 PMP 時當主要數字。
    Interrupts,
    /// 大量讀寫記憶體的時間比例（%，所有晶片優先用這個）：IOReport PMP「AF BW」的 ANE0 RD+WR 流量高於最低一檔的取樣數
    /// ÷ PMP 每秒取樣次數（約 4400）。閒置與只開著待命時 0%；M4 實測跟 ANE 耗電成正比。不等於使用率（Apple 不公開）。
    ActiveTime,
}

/// Neural Engine 一次取樣的狀態。Apple 不公開使用率，這裡只有活動量，意義見 source。
#[derive(Clone, Debug)]
pub struct AneSample {
    /// 活動量：Interrupts 時是每秒中斷次數，ActiveTime 時是有在讀寫記憶體的時間比例（0～100 %）。
    pub activity: f32,
    /// 數字的來源。
    pub source: AneSource,
    /// 每秒中斷次數（ane 0）；訂不到這個頻道的晶片（例如 M5）是 None。source 是 Interrupts 時跟 activity 相同。
    pub interrupts_per_sec: Option<f32>,
}

impl AneSample {
    /// 是否在運作（每秒至少 1 次中斷，或至少 1% 時間在讀寫記憶體）。
    pub fn busy(&self) -> bool { self.activity >= 1.0 }

    /// 數字的單位：中斷是「次/秒」、活動時間是「%」。
    pub fn unit(&self) -> &'static str {
        match self.source { AneSource::Interrupts => "次/秒", AneSource::ActiveTime => "%" }
    }

    /// 帶單位的字樣：「120 次/秒」或「98%」。
    pub fn text(&self) -> String {
        match self.source {
            AneSource::Interrupts => format!("{:.0} 次/秒", self.activity),
            AneSource::ActiveTime => format!("{:.0}%", self.activity),
        }
    }
}

/// 系統熱狀態（NSProcessInfo.thermalState）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThermalState {
    /// 正常。
    Nominal,
    /// 偏熱。
    Fair,
    /// 嚴重。
    Serious,
    /// 危急。
    Critical,
}

/// 功耗、風扇與散熱一次取樣的狀態；全部來自每秒更新一次的感測器執行緒，讀不到的是 None。
#[derive(Clone, Debug)]
pub struct PowerSample {
    /// 整機功耗（瓦，SMC 的 PSTR）。
    pub system_w: Option<f32>,
    /// 風扇目前轉速（rpm）；沒有風扇時是 None。
    pub fan_rpm: Option<f32>,
    /// 風扇最低轉速（rpm）。
    pub fan_min: Option<f32>,
    /// 風扇最高轉速（rpm）。
    pub fan_max: Option<f32>,
    /// 記憶體溫度（平均與最高，°C）。
    pub memory_temp: Option<TempPair>,
    /// 系統熱狀態。
    pub thermal: ThermalState,
}

/// 電池充電狀態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    /// 接上電源、正在充電。
    Charging,
    /// 沒接電源、用電池供電。
    Discharging,
    /// 接上電源但沒在充電（例如達到充電上限、最佳化電池充電暫停中）。
    NotCharging,
    /// 接上電源、已充飽。
    Full,
}

/// 電池一次取樣的狀態；來自 IORegistry 的 AppleSmartBattery（不需權限），溫度來自 SMC 的 TB*T。
/// 由感測器執行緒每秒讀一次；電池晶片本身大約每幾秒才更新一次數字。讀不到的欄位是 None。
#[derive(Clone, Debug)]
pub struct BatterySample {
    /// 電量（%，同選單列顯示的數字）。
    pub percent: f32,
    /// 充電狀態。
    pub state: ChargeState,
    /// 是否接上外部電源。
    pub external: bool,
    /// 電池電壓（伏特）。
    pub voltage: f32,
    /// 電池電流（毫安培；充電為正、放電為負）。
    pub amperage_ma: f32,
    /// 目前剩餘容量（mAh）。
    pub remaining_mah: Option<u32>,
    /// 目前充飽時的容量（mAh）。
    pub full_mah: Option<u32>,
    /// 出廠設計容量（mAh）。
    pub design_mah: Option<u32>,
    /// 充電循環次數。
    pub cycle_count: Option<u32>,
    /// 設計循環次數（Apple 標的壽命，通常 1000）。
    pub design_cycles: Option<u32>,
    /// 預估還能用多久（分鐘）；只在放電時有，系統還在估算時是 None。
    pub minutes_to_empty: Option<u32>,
    /// 預估多久充飽（分鐘）；只在充電時有，系統還在估算時是 None。
    pub minutes_to_full: Option<u32>,
    /// 電池溫度（°C，SMC 的 TB*T 平均）。
    pub temp: Option<f32>,
    /// 電源轉接器名稱（例如「96W USB-C Power Adapter」）；沒接時 None。
    pub adapter_name: Option<String>,
    /// 電源轉接器協商的瓦數；沒接時 None。
    pub adapter_watts: Option<f32>,
    /// 從轉接器輸入整機的功率（瓦，PowerTelemetryData 的 SystemPowerIn）；沒接時 None。
    pub adapter_input_w: Option<f32>,
    /// 整機負載（瓦，PowerTelemetryData 的 SystemLoad）；接著電源時 = 轉接器輸入 − 充電功率。讀不到時 None。
    pub system_load_w: Option<f32>,
    /// 轉接器轉換損耗（瓦，估計值：PowerTelemetryData 的 AdapterEfficiencyLoss × 3.6 ÷ 1000）；沒接時 None。
    pub adapter_loss_w: Option<f32>,
    /// 各 USB-C 埠正在對外供電的狀態（PowerOutDetails）；沒有資料時是空的。
    pub ports: Vec<PortPower>,
}

/// 一個 USB-C 埠對外供電的狀態。
#[derive(Clone, Debug, PartialEq)]
pub struct PortPower {
    /// 埠編號（PowerOutDetails 的 PortIndex，對應 IORegistry 的 Port-USB-C@編號）。
    pub index: u32,
    /// 目前輸出功率（瓦）。
    pub watts: f32,
    /// 協商的電壓（伏特）。
    pub volts: f32,
    /// 目前電流（安培）。
    pub amps: f32,
    /// 這個埠可供電的上限（瓦，PDPowermW）；讀不到時 None。
    pub limit_w: Option<f32>,
    /// 插在這個埠上的 USB 裝置名稱（例如「iPhone」；接 Hub 時會有好幾個）；認不出來時是空的。
    pub devices: Vec<String>,
}

/// 媒體引擎一次取樣的狀態：各單元有在讀寫記憶體的時間比例（%，PMP「AF BW」有流量的取樣數 ÷ 取樣頻率），不等於使用率。
/// M5 實測：硬體 HEVC 編碼時 AVE 約 100%、解碼時 AVD 約 47%，兩者都會用到 MSR。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaSample {
    /// 影片編碼器（AVE）：錄影、轉檔、視訊會議、螢幕分享。
    pub encode: f32,
    /// 影片解碼器（AVD）：播放影片。
    pub decode: f32,
    /// 縮放／格式轉換器（MSR）。
    pub scaler: f32,
    /// JPEG 編解碼器；沒有這個單元時 None。
    pub jpeg: Option<f32>,
}

/// 一個螢幕（system_profiler SPDisplaysDataType；亮度另外讀）。
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    /// CGDirectDisplayID。
    pub id: u32,
    /// 名稱（內建螢幕是「Color LCD」，外接是螢幕型號）。
    pub name: String,
    /// 種類的中文名稱，例如「內建 Liquid Retina」「外接螢幕」。
    pub kind: String,
    /// 是否為內建螢幕。
    pub builtin: bool,
    /// 是否為主螢幕。
    pub main: bool,
    /// 目前的解析度（點，「看起來像」的那個）；讀不到時 None。
    pub resolution: Option<(u32, u32)>,
    /// 實際輸出的像素；讀不到時 None。
    pub pixels: Option<(u32, u32)>,
    /// 更新率（Hz）；讀不到時 None。
    pub refresh_hz: Option<f32>,
    /// 亮度滑桿（%，DisplayServices）；外接螢幕通常讀不到。
    pub brightness: Option<f32>,
}

/// 一個已連線的藍牙裝置（system_profiler SPBluetoothDataType）。
#[derive(Clone, Debug, PartialEq)]
pub struct BluetoothDevice {
    /// 裝置名稱（使用者取的，例如「某某的 AirPods Pro」）。
    pub name: String,
    /// 種類的中文名稱：耳機、滑鼠、鍵盤、觸控板，其他照 system_profiler 的原樣。
    pub kind: String,
    /// 各部位的電量（AirPods 是左耳、右耳、充電盒；單一電池的裝置是「電量」）；裝置沒回報時是空的。
    pub batteries: Vec<BluetoothBattery>,
}

/// 藍牙裝置某個部位的電量。
#[derive(Clone, Debug, PartialEq)]
pub struct BluetoothBattery {
    /// 部位：左耳、右耳、充電盒、電量。
    pub part: String,
    /// 電量（%）。
    pub percent: f32,
}

/// Time Machine 狀態（tmutil，不需權限）。
#[derive(Clone, Debug, PartialEq)]
pub struct TimeMachineInfo {
    /// 是否正在備份。
    pub running: bool,
    /// 備份階段（backupd 的英文名稱，例如「Copying」）；沒在備份時 None。
    pub phase: Option<String>,
    /// 完成百分比（0～100）；沒在備份或還算不出來時 None。
    pub percent: Option<f32>,
    /// 預估還要多久（秒）；算不出來時 None（備份很短時常常沒有）。
    pub remaining_secs: Option<f64>,
    /// 這次備份已經複製了多少（位元組）；不在複製階段時 None。比 percent 可靠：percent 是邊複製邊估的，可能停在 50% 就結束。
    pub copied_bytes: Option<u64>,
    /// 最近一次備份完成的時間；從沒備份過或讀不到時 None。
    pub last_backup: Option<std::time::SystemTime>,
    /// 目的地的掛載點，例如「/Volumes/TimeMachine」；沒掛上時 None。
    pub destination: Option<String>,
    /// 目的地所在的實體磁碟編號（同 DiskSample.index）；網路目的地或沒掛上時 None。
    pub disk_index: Option<u32>,
}

/// 麥克風、播放聲音與相機的使用狀況（CoreAudio 行程物件與 CoreMediaIO，不需權限）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AvUsage {
    /// 正在用麥克風（任何音訊輸入裝置）的 App 名稱，依名稱排序、不重複；沒有時空的。
    pub mic_apps: Vec<String>,
    /// 正在播放聲音的 App 名稱，依名稱排序、不重複；沒有時空的。
    pub playing_apps: Vec<String>,
    /// 每台相機的（名稱, 是否有程式在用）；沒有相機時空的。系統不告訴我們是哪個程式在用。
    pub cameras: Vec<(String, bool)>,
}

impl AvUsage {
    /// 有沒有程式正在用麥克風或任何一台相機（側欄用醒目色提示）。
    pub fn capturing(&self) -> bool {
        !self.mic_apps.is_empty() || self.cameras.iter().any(|c| c.1)
    }
}

/// 一個正在阻止睡眠的電源斷言（IOPMCopyAssertionsByProcess）。
#[derive(Clone, Debug, PartialEq)]
pub struct SleepBlocker {
    /// App 名稱（同 App 排行的合併方式：.app 的名字，或行程名稱）。
    pub app: String,
    /// 行程 pid。
    pub pid: i32,
    /// 擋的是什麼：阻止系統睡眠、阻止螢幕關閉、阻止睡眠（含闔蓋）。
    pub kind: String,
    /// App 給的原因（AssertName，例如「caffeinate command-line tool」「Playing audio」）。
    pub reason: String,
    /// 已經擋了多久（秒）；讀不到時 None。
    pub seconds: Option<f64>,
}

/// 一個實體連接埠的狀態（IORegistry 的 IOPort）。
#[derive(Clone, Debug)]
pub struct PortInfo {
    /// 埠的識別字（IORegistry 的 Description，例如「Port-USB-C@2」「Port-MagSafe 3@1」）。
    pub id: String,
    /// 種類，例如「USB-C」「MagSafe 3」。
    pub kind: String,
    /// 同種類裡的編號（USB-C 1、USB-C 2…；USB-C 的編號就是電池 PowerOutDetails 的 PortIndex）。
    pub number: u32,
    /// 是否有東西接著。
    pub connected: bool,
    /// 正在用的傳輸（USB2、USB3、DisplayPort、CIO＝Thunderbolt／USB4），不含 CC。
    pub transports: Vec<String>,
    /// 這個埠支援的傳輸，不含 CC。
    pub supported: Vec<String>,
    /// 接著充電器時協商出的規格；沒有時 None。
    pub power_in: Option<PowerContract>,
    /// 插在這個埠上的 USB 裝置（接 Hub 時是 Hub 底下的裝置）。
    pub devices: Vec<UsbDevice>,
    /// 接在這個埠上、正在輸出畫面的螢幕（埠的 DisplayPort 傳輸回報的；HDMI 埠在系統裡也走 DisplayPort）。
    pub displays: Vec<PortDisplay>,
}

/// 接在某個埠上的一台螢幕。
#[derive(Clone, Debug, PartialEq)]
pub struct PortDisplay {
    /// 螢幕名稱（EDID 裡的），例如「ASUS VA32U」。
    pub name: String,
    /// 連線速率說明，例如「8.1 Gbps (HBR3)」；讀不到時空字串。
    pub link: String,
    /// 使用的通道數（1、2、4）；讀不到時 0。
    pub lanes: u32,
}

/// 充電器協商出的供電規格（USB-PD 的 WinningPowerSourceOption）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PowerContract {
    /// 最大功率（瓦）。
    pub watts: f32,
    /// 電壓（伏特）。
    pub volts: f32,
    /// 最大電流（安培）。
    pub amps: f32,
}

/// 一個 USB 裝置。
#[derive(Clone, Debug, PartialEq)]
pub struct UsbDevice {
    /// 名稱，例如「iPhone」。
    pub name: String,
    /// 廠商，例如「Apple Inc.」；讀不到時空字串。
    pub vendor: String,
    /// 連線速度（位元/秒，480000000 是 USB 2.0 高速）；讀不到時 0。
    pub speed_bps: u64,
}

/// 一個 App（同一個 .app 底下的所有行程合併；不在 .app 裡的行程各自一筆）這段時間的資源用量。
#[derive(Clone, Debug)]
pub struct AppUsage {
    /// App 名稱（.app 的名字，或行程名稱）。
    pub name: String,
    /// 行程數。
    pub processes: u32,
    /// CPU 的數字（CPU、CPU 能耗、記憶體、磁碟）讀不讀得到；root 與其他使用者的行程只有 GPU 與網路，這時是 false。
    pub cpu_known: bool,
    /// CPU 使用率（%，100 = 一顆核心，同活動監視器）。
    pub cpu_percent: f32,
    /// GPU 使用率（%，100 = 整顆 GPU；GPU 驅動程式記的各用戶端 GPU 時間，root 行程也讀得到）。
    pub gpu_percent: f32,
    /// CPU 能耗（瓦，rusage 的 ri_energy_nj；只算 CPU，不含 GPU、螢幕）。
    pub energy_w: f32,
    /// 記憶體（位元組，phys_footprint，同活動監視器的「記憶體」欄）。
    pub memory: u64,
    /// 磁碟讀取（位元組/秒）。
    pub disk_read_bps: f64,
    /// 磁碟寫入（位元組/秒）。
    pub disk_write_bps: f64,
    /// 網路接收（位元組/秒，nettop 量的，約每 5 秒更新；App 剛出現的前 10 秒左右是 0）。
    pub net_in_bps: f64,
    /// 網路傳送（位元組/秒，同上）。
    pub net_out_bps: f64,
}

/// 各 App 的資源用量（proc_pid_rusage，不需權限，但只讀得到自己的行程）；感測器執行緒每秒讀一次。
#[derive(Clone, Debug)]
pub struct AppsSample {
    /// App，依 CPU 能耗由高到低；只留前段與記憶體、GPU 用最多的幾個。
    pub apps: Vec<AppUsage>,
    /// 讀得到的行程數。
    pub readable: u32,
    /// 全部行程數。
    pub total: u32,
    /// 讀不到的行程（root、其他使用者）合計的 CPU 使用率（%，整機 − 讀得到的合計）；算不出來時 None。
    pub others_cpu_percent: Option<f32>,
    /// 讀得到的行程 CPU 能耗合計（瓦）。
    pub energy_total_w: f32,
}

/// 某個單元一次取樣的記憶體頻寬。
#[derive(Clone, Debug)]
pub struct BandwidthUnit {
    /// PMP 的單元名，例如「EACC0」（CPU 節能核心叢集）、「PACC0」（效能核心叢集）、「AGX」（GPU）。畫面負責換成中文。
    pub name: String,
    /// 平均頻寬（GB/s，讀＋寫，單元送出的流量）；計數器最小一檔 1 GB/s，低於 1 的數字很粗。
    pub gbps: f32,
    /// 碰到計數器刻度上限（32 GB/s），實際可能更高。
    pub clipped: bool,
}

/// 記憶體頻寬一次取樣的狀態；來自 PMP 的 IOReport 頻寬統計（私有），感測器執行緒每秒讀一次。
/// 總量是記憶體控制器讀寫 DRAM 的量；各單元是它們送出到晶片內部匯流排的流量，加起來不等於總量。
/// 計數器沒有零流量檔：總量最小一檔 4 GB/s、單元 1 GB/s，低於一檔的數字只能當「很少」看。
#[derive(Clone, Debug)]
pub struct BandwidthSample {
    /// DRAM 讀寫總頻寬（GB/s）。
    pub total_gbps: f32,
    /// DRAM 讀取（GB/s）；低流量時跟寫入一樣停在最小一檔附近，加起來會比總量多。讀不到時 None。
    pub read_gbps: Option<f32>,
    /// DRAM 寫入（GB/s）；讀不到時 None。
    pub write_gbps: Option<f32>,
    /// 總量碰到計數器刻度上限（128 GB/s）。
    pub total_clipped: bool,
    /// 各單元，依 PMP 給的順序。
    pub units: Vec<BandwidthUnit>,
}

impl BatterySample {
    /// 電池功率（瓦）：電壓 × 電流；充電為正、放電為負。
    pub fn power_w(&self) -> f32 { self.voltage * self.amperage_ma / 1000.0 }

    /// 健康度（%）：充飽容量 ÷ 設計容量，新電池常略超過 100，截在 100；容量讀不到時 None。
    pub fn health_percent(&self) -> Option<f32> {
        match (self.full_mah, self.design_mah) {
            (Some(f), Some(d)) if d > 0 => Some((f as f32 / d as f32 * 100.0).min(100.0)),
            _ => None,
        }
    }
}

/// 【職責】CPU 拓撲：核心（含效能／節能類型）與快取。啟動時偵測一次，之後不變。
#[derive(Clone, Debug)]
pub struct CpuTopology {
    /// 晶片名稱，例如「Apple M4」。
    pub name: String,
    /// 依作業系統的邏輯處理器順序排列的核心（Apple 晶片沒有 SMT，一顆核心一個邏輯處理器）。
    pub cores: Vec<CoreInfo>,
    /// 效能核心 L1 資料快取（每顆，位元組）。
    pub p_l1d: u64,
    /// 效能核心 L2 快取（每個叢集，位元組）。
    pub p_l2: u64,
    /// 節能核心 L1 資料快取（每顆，位元組）。
    pub e_l1d: u64,
    /// 節能核心 L2 快取（每個叢集，位元組）。
    pub e_l2: u64,
    /// 效能核心時脈上限（MHz）；讀不到時是 None。
    pub p_max_mhz: Option<f32>,
    /// 節能核心時脈上限（MHz）；讀不到時是 None。
    pub e_max_mhz: Option<f32>,
}

impl CpuTopology {
    /// 效能核心數。
    pub fn performance_core_count(&self) -> usize { self.cores.iter().filter(|c| c.is_performance).count() }
    /// 節能核心數。
    pub fn efficient_core_count(&self) -> usize { self.cores.len() - self.performance_core_count() }
}

/// 一顆實體核心。index 是 CpuTopology::cores 裡的位置，也等於作業系統的邏輯處理器編號；
/// cluster_index 是它在自己叢集裡的順序（P0、P1… 或 E0、E1… 的數字）。
#[derive(Clone, Debug)]
pub struct CoreInfo {
    /// 在 cores 裡的位置。
    pub index: usize,
    /// 是否為效能核心。
    pub is_performance: bool,
    /// 在自己叢集裡的順序。
    pub cluster_index: usize,
}

/// 【職責】不會隨時間變的系統資訊，建構時就全部查好。
/// 【執行緒】建好後唯讀，可跨執行緒共用。
#[derive(Debug)]
pub struct StaticInfo {
    /// CPU 拓撲。
    pub cpu: CpuTopology,
    /// 機型名稱，例如「Mac mini」。
    pub model_name: String,
    /// 機型代碼，例如「Mac16,10」。
    pub model_id: String,
    /// macOS 版本，例如「27.2.1」。
    pub os_version: String,
    /// 實體記憶體總量（位元組）。
    pub memory_total: u64,
    /// GPU 核心數；讀不到時是 None。
    pub gpu_cores: Option<u32>,
    /// GPU 時脈上限（MHz）；讀不到時是 None。
    pub gpu_max_mhz: Option<f32>,
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 從 Windows Rust 版移植；Mac 沒有 NPU 使用率、GPU 引擎分類、控制代碼、已認可記憶體這些欄位，
//   改成 AneSample（中斷次數）、GpuSample 的 renderer/tiler、平均負載、活動監視器的記憶體分類。
//   各來源的實測結果與陷阱見 probe/src/main.rs 的 AI-NOTES 與記憶檔 osview-mac-decisions。
// 2026-12-13 M5（Mac17,3）的「ane 0」中斷頻道在 IOReportCopyAllChannels 列得出來，但 CopyChannelsInGroup 拿不到、
//   用全部頻道硬訂也失敗（ANE 疑似搬進 exclave，IORegistry 有 ANEExclaveProxy）。改用 PMP「AF BW」的 ANE0 RD+WR：
//   閒置是 0，Vision 分類負載下約每秒 4400（PMP 頻寬計數器的取樣頻率，等於「一直在讀寫」），所以 AneSample 加了 source。
//   PMP 讀取慢（約 12 ms），由感測器執行緒每秒讀一次，M5 的 ANE 數字是每秒更新。
// 2026-12-13 加入 BatterySample（AppleSmartBattery）。MacBook Air／Pro（Mac17,3）實測：mAh 欄位只在巢狀的
//   BatteryData 字典裡、頂層沒有 Temperature，所以溫度改讀 SMC TB0T～TB2T；剩餘時間 65535 代表「估算中」。
// 2026-12-10 DisplaySmoother（render/smoother.rs）會逐欄平滑這裡的數值；新增數值欄位時那邊要一起補。
// #endregion
