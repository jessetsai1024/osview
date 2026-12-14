//! 取樣引擎：持有 IOReport 訂閱、CPU tick 基準、磁碟與網卡追蹤器、GPU 節點與歷史環狀緩衝區，
//! 一次呼叫 sample 就讀完所有快速資料來源、組出一份 Snapshot。不含執行緒與排程（那在 sampler.rs），也不碰 SMC。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::disks::DiskTracker;
use crate::gpu::GpuReader;
use crate::ioreport::{FreqTables, Reading, Reporter};
use crate::nics::NicTracker;
use crate::sensors::SensorReadings;
use crate::sys;
use osview_model::*;

/// IOReport 兩次讀取的最短間隔。一次讀取約 3 毫秒（CPU 時脈狀態就佔 2 毫秒），30 次/秒時每次都讀會超過預算，
/// 所以 10 次/秒以上的頻率改成約每 0.1 秒讀一次、中間沿用。略小於 100 毫秒，讓 10 次/秒時每次都會讀到新值。
const IOREPORT_MIN_INTERVAL: Duration = Duration::from_millis(90);

/// 固定長度的環狀緩衝區；to_vec 依時間由舊到新排列，還沒填到的格子是 NaN。
struct Ring {
    data: Vec<f32>,
    next: usize,
}

impl Ring {
    fn new(len: usize) -> Ring {
        Ring { data: vec![f32::NAN; len], next: 0 }
    }

    /// 用一段已依時間排好（由舊到新）的資料建緩衝區，換頻率時用。
    fn from_ordered(data: Vec<f32>) -> Ring {
        Ring { data, next: 0 }
    }

    fn push(&mut self, v: f32) {
        self.data[self.next] = v;
        self.next = (self.next + 1) % self.data.len();
    }

    fn to_vec(&self) -> Vec<f32> {
        let mut a = Vec::with_capacity(self.data.len());
        a.extend_from_slice(&self.data[self.next..]);
        a.extend_from_slice(&self.data[..self.next]);
        a
    }
}

/// 各項歷史曲線的集合；一次取樣中每個指標 push 一筆，沒出現的指標補 NaN，讓曲線斷開而不是停在舊值。
struct Recorder {
    rings: HashMap<String, Ring>,
    touched: HashSet<String>,
    len: usize,
}

impl Recorder {
    fn push(&mut self, key: String, value: f32) {
        let len = self.len;
        self.rings.entry(key.clone()).or_insert_with(|| Ring::new(len)).push(value);
        self.touched.insert(key);
    }

    fn push_str(&mut self, key: &str, value: f32) {
        if let Some(r) = self.rings.get_mut(key) {
            r.push(value);
            if !self.touched.contains(key) {
                self.touched.insert(key.to_string());
            }
        } else {
            self.push(key.to_string(), value);
        }
    }

    /// 一次取樣結束：沒 push 到的鍵補 NaN，回傳依時間排好的歷史（索引 0 最舊）。
    fn finish(&mut self) -> HashMap<String, Arc<[f32]>> {
        for (key, ring) in self.rings.iter_mut() {
            if !self.touched.contains(key) {
                ring.push(f32::NAN);
            }
        }
        self.touched.clear();
        self.rings.iter().map(|(k, r)| (k.clone(), Arc::from(r.to_vec()))).collect()
    }

    /// 歷史依時間換算到新頻率：新陣列第 j 格對應「距今 (新長度-1-j)/新頻率 秒」，在舊陣列上線性內插，
    /// 這樣切換頻率時曲線不清空、時間軸也不會被拉伸。
    fn change_rate(&mut self, old_rate: u32, new_rate: u32) {
        let new_len = history_length_for(new_rate);
        for ring in self.rings.values_mut() {
            let old = ring.to_vec();
            let old_len = old.len();
            let mut resampled = vec![f32::NAN; new_len];
            for (j, slot) in resampled.iter_mut().enumerate() {
                let pos = old_len as f64 - 1.0 - (new_len - 1 - j) as f64 / new_rate as f64 * old_rate as f64;
                if pos < 0.0 {
                    continue;
                }
                let i0 = pos.floor() as usize;
                let i1 = (i0 + 1).min(old_len - 1);
                let (a, b, f) = (old[i0], old[i1], (pos - i0 as f64) as f32);
                *slot = if a.is_nan() { b } else if b.is_nan() { a } else { a + (b - a) * f };
            }
            *ring = Ring::from_ordered(resampled);
        }
        self.len = new_len;
    }
}

/// 【職責】取樣引擎：持有所有快速資料來源的「上一次」基準與歷史環狀緩衝區，每次 sample 組成一份 Snapshot。
/// 【生命週期】由 Sampler 建立；prime 之後的第一次 sample 才有正確的速率。換頻率時由呼叫端呼叫 change_rate。
/// 【執行緒】不是執行緒安全的；同一時間只能由一條執行緒用（取樣執行緒，或 sample_once 的呼叫端）。
/// 【設計備註】溫度、功耗、風扇、行程數不在這裡讀：呼叫端把感測器執行緒最近的讀值傳進 sample。
///   所有速率（磁碟、網路、GPU 能量、ANE 中斷）都除以「兩次實際讀取之間的時間」，不是排定的取樣間隔。
pub(crate) struct Engine {
    static_info: Arc<StaticInfo>,
    active_rate: u32,
    rec: Recorder,
    reporter: Option<Reporter>,
    last_io: Option<(Reading, Instant)>,
    prev_ticks: Vec<[u64; 4]>,
    /// 上次讀到的記憶體累計計數（壓縮、解壓縮、swap in、swap out）與時刻，算速率用。
    prev_vm: Option<([u64; 4], Instant)>,
    last_per_core: Vec<f32>,
    last_total: f32,
    /// 最近 THROTTLE_WINDOW 內每次取樣的（時刻、效能核心叢集時脈 MHz、效能核心平均使用率 %），判斷降頻用。
    p_window: VecDeque<(Instant, f32, f32)>,
    /// 上一次取樣是否判定為降頻中；throttle_ratio 靠它做遲滯，避免在門檻附近閃。
    throttling: bool,
    disks: DiskTracker,
    nics: NicTracker,
    gpu: Option<GpuReader>,
    e_count: usize,
    p_count: usize,
    boot: Option<SystemTime>,
    primed: bool,
}

impl Engine {
    /// 【行為】建立引擎並開好 IOReport 訂閱與 GPU 節點（讀不到的來源維持 None）；rate 是起始取樣頻率（必須是允許值）。
    pub fn new(static_info: Arc<StaticInfo>, tables: FreqTables, rate: u32) -> Engine {
        let p_count = static_info.cpu.performance_core_count();
        let e_count = static_info.cpu.efficient_core_count();
        let n = static_info.cpu.cores.len();
        Engine {
            static_info,
            active_rate: rate,
            rec: Recorder { rings: HashMap::new(), touched: HashSet::new(), len: history_length_for(rate) },
            reporter: Reporter::new(tables),
            last_io: None,
            prev_ticks: Vec::new(),
            prev_vm: None,
            last_per_core: vec![0.0; n],
            last_total: 0.0,
            p_window: VecDeque::new(),
            throttling: false,
            disks: DiskTracker::new(),
            nics: NicTracker::new(),
            gpu: GpuReader::open(),
            e_count,
            p_count,
            boot: sys::boot_time(),
            primed: false,
        }
    }

    /// 目前生效的取樣頻率。
    pub fn active_rate(&self) -> u32 {
        self.active_rate
    }

    /// 是否已經 prime 過（各速率來源都有第一筆基準）。
    pub fn is_primed(&self) -> bool {
        self.primed
    }

    /// 【行為】讀一次所有速率型來源當基準（CPU tick、IOReport、磁碟、網卡），結果丟掉、不進歷史。
    ///   之後隔一個取樣間隔再 sample，第一份快照的速率才有意義。
    pub fn prime(&mut self) {
        self.prev_ticks = sys::cpu_ticks();
        if let Some(r) = self.reporter.as_mut() {
            let _ = r.sample(self.e_count, self.p_count);
        }
        self.last_io = None;
        let _ = self.disks.sample(None);
        let _ = self.nics.sample();
        self.primed = true;
    }

    /// 【行為】把取樣頻率換成 rate：歷史依時間重新取樣，不清空。rate 等於目前頻率時不做事。
    pub fn change_rate(&mut self, rate: u32) {
        if rate == self.active_rate {
            return;
        }
        self.rec.change_rate(self.active_rate, rate);
        self.active_rate = rate;
    }

    /// 【何時能呼叫】prime 之後（沒 prime 也能叫，只是第一份速率是 0）。
    /// 【行為】讀所有快速來源，組成以 time 為時間的快照，並把各指標推進歷史；
    ///   sensors 是感測器執行緒最近的讀值（沒有就是 None，對應欄位也是 None，行程數給 0）。
    pub fn sample(&mut self, time: Instant, sensors: Option<&SensorReadings>) -> Snapshot {
        let si = self.static_info.clone();
        let io = self.read_ioreport();
        let cpu = self.sample_cpu(&si, io.as_ref(), sensors);
        let memory = sample_memory(si.memory_total, &mut self.rec, &mut self.prev_vm);
        let mut disks = self.disks.sample(sensors.and_then(|s| s.ssd_temp));
        if let Some(d) = disks.iter_mut().find(|d| d.internal) {
            d.smart = sensors.and_then(|s| s.smart.clone());
        }
        for d in &disks {
            self.rec.push(keys::disk_active(d.index), d.active);
            self.rec.push(keys::disk_read(d.index), d.read_bps as f32);
            self.rec.push(keys::disk_write(d.index), d.write_bps as f32);
        }
        let mut nics = self.nics.sample();
        if let Some(w) = sensors.and_then(|s| s.wifi.as_ref()) {
            if let Some(n) = nics.iter_mut().find(|n| n.key == w.interface) {
                n.wifi = Some(w.clone());
            }
        }
        for n in &nics {
            self.rec.push(keys::nic_send(&n.key), n.send_bps as f32);
            self.rec.push(keys::nic_recv(&n.key), n.recv_bps as f32);
        }
        let gpu = self.sample_gpu(io.as_ref(), sensors);
        // ANE：感測器執行緒每秒讀的 PMP 時間比例優先（M4、M5 都有），中斷次數（M4）附在旁邊；讀不到 PMP 時才用中斷次數
        let irq = io.as_ref().and_then(|r| r.ane_per_sec);
        let ane = match (sensors.and_then(|s| s.ane_active_percent), irq) {
            (Some(p), _) => Some(AneSample { activity: p, source: AneSource::ActiveTime, interrupts_per_sec: irq }),
            (None, Some(v)) => Some(AneSample { activity: v, source: AneSource::Interrupts, interrupts_per_sec: Some(v) }),
            (None, None) => None,
        };
        if let Some(a) = &ane {
            self.rec.push_str(keys::ANE_ACTIVITY, a.activity);
        }
        let power = PowerSample {
            system_w: sensors.and_then(|s| s.system_w),
            fan_rpm: sensors.and_then(|s| s.fan_rpm),
            fan_min: sensors.and_then(|s| s.fan_min),
            fan_max: sensors.and_then(|s| s.fan_max),
            memory_temp: sensors.and_then(|s| s.mem_temp),
            thermal: sensors.map_or(ThermalState::Nominal, |s| s.thermal),
        };
        if let Some(w) = power.system_w {
            self.rec.push_str(keys::POWER_SYSTEM, w);
        }
        if let Some(f) = power.fan_rpm {
            self.rec.push_str(keys::FAN, f);
        }
        let bandwidth = sensors.and_then(|s| s.bandwidth.clone());
        if let Some(b) = &bandwidth {
            self.rec.push_str(keys::BW_TOTAL, b.total_gbps);
            if let Some(v) = b.read_gbps {
                self.rec.push_str(keys::BW_READ, v);
            }
            if let Some(v) = b.write_gbps {
                self.rec.push_str(keys::BW_WRITE, v);
            }
            for u in &b.units {
                self.rec.push(keys::bw_unit(&u.name), u.gbps);
            }
        }
        let media = sensors.and_then(|s| s.media);
        if let Some(m) = &media {
            self.rec.push_str(keys::MEDIA_ENCODE, m.encode);
            self.rec.push_str(keys::MEDIA_DECODE, m.decode);
            self.rec.push_str(keys::MEDIA_SCALER, m.scaler);
        }
        let apps = sensors.and_then(|s| s.apps.clone());
        if let Some(a) = &apps {
            self.rec.push_str(keys::APPS_ENERGY, a.energy_total_w);
        }
        let ports = sensors.map(|s| s.ports.clone()).unwrap_or_default();
        let battery = sensors.and_then(|s| s.battery.clone());
        if let Some(b) = &battery {
            self.rec.push_str(keys::PORTS_OUT, b.ports.iter().map(|p| p.watts).sum());
        }
        if let Some(b) = &battery {
            let w = b.power_w();
            self.rec.push_str(keys::BATTERY_PERCENT, b.percent);
            self.rec.push_str(keys::BATTERY_CHARGE, w.max(0.0));
            self.rec.push_str(keys::BATTERY_DRAIN, (-w).max(0.0));
        }
        let history = self.rec.finish();
        Snapshot {
            window_seconds: MAX_WINDOW_SECONDS as f64,
            samples_per_second: self.active_rate,
            time,
            static_info: si,
            cpu,
            memory,
            disks,
            nics,
            gpu,
            ane,
            power,
            battery,
            bandwidth,
            apps,
            sleep_blockers: sensors.map(|s| s.sleep_blockers.clone()).unwrap_or_default(),
            av: sensors.map(|s| s.av.clone()),
            idle_seconds: sensors.and_then(|s| s.idle_secs),
            time_machine: sensors.and_then(|s| s.time_machine.clone()),
            ports,
            bluetooth: sensors.and_then(|s| s.bluetooth.clone()),
            media,
            displays: sensors.map(|s| s.displays.clone()).unwrap_or_default(),
            history: Arc::new(history),
        }
    }

    /// IOReport 最多每 IOREPORT_MIN_INTERVAL 讀一次；間隔內的取樣沿用上一次的結果（時脈、GPU 瓦數、ANE 中斷）。
    fn read_ioreport(&mut self) -> Option<Reading> {
        if let Some((r, at)) = &self.last_io
            && at.elapsed() < IOREPORT_MIN_INTERVAL
        {
            return Some(r.clone());
        }
        let r = self.reporter.as_mut()?.sample(self.e_count, self.p_count);
        self.last_io = r.clone().map(|r| (r, Instant::now()));
        r
    }

    fn sample_cpu(&mut self, si: &StaticInfo, io: Option<&Reading>, sensors: Option<&SensorReadings>) -> CpuSample {
        let ticks = sys::cpu_ticks();
        let topo = &si.cpu;
        let n = topo.cores.len();
        let mut per_core = self.last_per_core.clone();
        per_core.resize(n, 0.0);
        let mut total = self.last_total;
        if ticks.len() == self.prev_ticks.len() && !ticks.is_empty() {
            let (mut busy_all, mut all) = (0u64, 0u64);
            for (i, (c, p)) in ticks.iter().zip(&self.prev_ticks).enumerate() {
                let d: Vec<u64> = (0..4).map(|k| c[k].saturating_sub(p[k])).collect();
                let busy = d[0] + d[1] + d[3];
                let sum = busy + d[2];
                busy_all += busy;
                all += sum;
                // 這段時間一個 tick 都沒累積（取樣比 tick 還密）就沿用上一次的值
                if sum > 0 && i < n {
                    per_core[i] = (busy as f64 * 100.0 / sum as f64) as f32;
                }
            }
            if all > 0 {
                total = (busy_all as f64 * 100.0 / all as f64) as f32;
            }
        }
        if !ticks.is_empty() {
            self.prev_ticks = ticks;
        }
        self.last_per_core = per_core.clone();
        self.last_total = total;
        for (i, v) in per_core.iter().enumerate() {
            self.rec.push(keys::cpu_core(i), *v);
        }
        self.rec.push_str(keys::CPU_TOTAL, total);

        let core_mhz = io.map(|r| {
            topo.cores
                .iter()
                .map(|c| {
                    let v = if c.is_performance { &r.p_core_mhz } else { &r.e_core_mhz };
                    v.get(c.cluster_index).copied().unwrap_or(0.0)
                })
                .collect::<Vec<f32>>()
        });
        let p_cluster_mhz = io.and_then(|r| r.p_cluster_mhz);
        let e_cluster_mhz = io.and_then(|r| r.e_cluster_mhz);
        if let Some(v) = p_cluster_mhz {
            self.rec.push_str(keys::CPU_P_FREQ, v);
        }
        if let Some(v) = e_cluster_mhz {
            self.rec.push_str(keys::CPU_E_FREQ, v);
        }
        // 降頻判斷：效能核心叢集時脈與平均使用率，留最近 THROTTLE_WINDOW 的取樣
        let now = Instant::now();
        if let Some(mhz) = p_cluster_mhz {
            let p: Vec<f32> = topo.cores.iter().filter(|c| c.is_performance).filter_map(|c| per_core.get(c.index).copied()).collect();
            if !p.is_empty() {
                self.p_window.push_back((now, mhz, p.iter().sum::<f32>() / p.len() as f32));
            }
        }
        while self.p_window.front().is_some_and(|(t, _, _)| now.duration_since(*t) > THROTTLE_WINDOW) {
            self.p_window.pop_front();
        }
        let covered = self.p_window.front().map_or(Duration::ZERO, |(t, _, _)| now.duration_since(*t));
        let throttle = if covered >= THROTTLE_WINDOW.mul_f32(0.8) {
            let w: Vec<(f32, f32)> = self.p_window.iter().map(|&(_, m, b)| (m, b)).collect();
            topo.p_max_mhz.and_then(|max| throttle_ratio(&w, max, self.throttling))
        } else {
            None
        };
        self.throttling = throttle.is_some();
        let p_temp = sensors.and_then(|s| s.p_temp);
        let e_temp = sensors.and_then(|s| s.e_temp);
        let power_w = sensors.and_then(|s| s.cpu_w);
        if let Some(t) = p_temp {
            self.rec.push_str(keys::TEMP_P, t.avg);
        }
        if let Some(t) = e_temp {
            self.rec.push_str(keys::TEMP_E, t.avg);
        }
        if let Some(w) = power_w {
            self.rec.push_str(keys::POWER_CPU, w);
        }
        CpuSample {
            total,
            per_core,
            core_mhz,
            p_cluster_mhz,
            e_cluster_mhz,
            processes: sensors.and_then(|s| s.processes).unwrap_or(0),
            threads: sensors.and_then(|s| s.threads),
            load_avg: sys::load_avg(),
            uptime: self.boot.and_then(|b| SystemTime::now().duration_since(b).ok()).unwrap_or(Duration::ZERO),
            p_temp,
            e_temp,
            power_w,
            power_key: sensors.and_then(|s| s.cpu_w_key),
            throttle,
        }
    }

    fn sample_gpu(&mut self, io: Option<&Reading>, sensors: Option<&SensorReadings>) -> Option<GpuSample> {
        let st = self.gpu.as_ref()?.read()?;
        let g = GpuSample {
            // 整體使用率優先用 IOReport 的「有在工作的時間比例」（跟 powermetrics 一致）；讀不到 IOReport 時才退回 Device Utilization
            usage: io.and_then(|r| r.gpu_active_percent).unwrap_or(st.device),
            renderer: st.renderer,
            tiler: st.tiler,
            memory_used: st.in_use,
            memory_alloc: st.alloc,
            mhz: io.and_then(|r| r.gpu_mhz),
            power_w: io.and_then(|r| r.gpu_watts),
            temp: sensors.and_then(|s| s.gpu_temp),
        };
        self.rec.push_str(keys::GPU_USAGE, g.usage);
        self.rec.push_str(keys::GPU_RENDERER, g.renderer);
        self.rec.push_str(keys::GPU_TILER, g.tiler);
        self.rec.push_str(keys::GPU_MEMORY, g.memory_used as f32);
        if let Some(v) = g.mhz {
            self.rec.push_str(keys::GPU_FREQ, v);
        }
        if let Some(v) = g.power_w {
            self.rec.push_str(keys::POWER_GPU, v);
        }
        if let Some(t) = g.temp {
            self.rec.push_str(keys::TEMP_GPU, t.avg);
        }
        Some(g)
    }
}

/// 記憶體：活動監視器的分類。app = 匿名頁 − 可清除、wired、壓縮器、快取檔案 = 檔案頁 + 可清除、
/// free = 空閒頁 − 預讀頁（預讀頁已算在檔案頁裡，同 vm_stat 的 Pages free）。
fn sample_memory(total: u64, rec: &mut Recorder, prev_vm: &mut Option<([u64; 4], Instant)>) -> MemorySample {
    let page = sys::page_size();
    let v = sys::vm_pages().unwrap_or_default();
    // 累計計數換成速率（位元組/秒）；第一次沒有基準時是 0
    let now = Instant::now();
    let counts = [v.compressions, v.decompressions, v.swapins, v.swapouts];
    let rates = match prev_vm.replace((counts, now)) {
        Some((p, t)) if now > t => {
            let secs = now.duration_since(t).as_secs_f64();
            let r = |i: usize| counts[i].saturating_sub(p[i]) as f64 * page as f64 / secs;
            [r(0), r(1), r(2), r(3)]
        }
        _ => [0.0; 4],
    };
    let (swap_used, swap_total) = sys::swap_usage();
    let pressure = match sys::pressure_level() {
        4 => MemoryPressure::Critical,
        2 => MemoryPressure::Warning,
        _ => MemoryPressure::Normal,
    };
    let m = MemorySample {
        total,
        app: v.internal.saturating_sub(v.purgeable) * page,
        wired: v.wired * page,
        compressed: v.compressor * page,
        cached_files: (v.external + v.purgeable) * page,
        free: v.free.saturating_sub(v.speculative) * page,
        swap_used,
        swap_total,
        pressure,
        compress_bps: rates[0],
        decompress_bps: rates[1],
        swapin_bps: rates[2],
        swapout_bps: rates[3],
    };
    rec.push_str(keys::MEMORY_PERCENT, m.percent());
    rec.push_str(keys::MEMORY_PRESSURE, m.pressure_percent());
    rec.push_str(keys::MEMORY_COMPRESS, m.compress_bps as f32);
    rec.push_str(keys::MEMORY_DECOMPRESS, m.decompress_bps as f32);
    rec.push_str(keys::MEMORY_SWAPIN, m.swapin_bps as f32);
    rec.push_str(keys::MEMORY_SWAPOUT, m.swapout_bps as f32);
    m
}

/// 判斷降頻用的時間窗：逐秒的叢集時脈在降頻時會在上限與上限的 85% 之間跳，看單一取樣會一直閃。
const THROTTLE_WINDOW: Duration = Duration::from_secs(15);

/// 【行為】window 是一段時間內每次取樣的（效能核心叢集時脈 MHz、效能核心平均使用率 %）。平均使用率 ≥ 80%
///   且平均時脈低於上限 max_mhz 的門檻時，回傳平均時脈 ÷ 上限（正在降頻）；否則（含空的、上限不合理）None。
///   門檻有遲滯：還沒降頻時要低於 97% 才算開始，已經在降頻（was_throttling）時要回到 98% 以上才算結束。
///   不忙時時脈本來就會往下調，不算降頻。
/// 【AI-NOTES】遲滯是 12-14 下午第二次燒機加的：15 秒平均剛跌破 97% 時會在門檻上下晃，
///   實測第 220 秒亮、230 秒熄一秒、231 秒又亮。拿三份紀錄重播，97%／98% 遲滯都只切換 1 次。
fn throttle_ratio(window: &[(f32, f32)], max_mhz: f32, was_throttling: bool) -> Option<f32> {
    if window.is_empty() || max_mhz <= 0.0 { return None; }
    let n = window.len() as f32;
    let busy = window.iter().map(|w| w.1).sum::<f32>() / n;
    let k = window.iter().map(|w| w.0).sum::<f32>() / n / max_mhz;
    let limit = if was_throttling { 0.98 } else { 0.97 };
    (busy >= 80.0 && k < limit).then_some(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_needs_busy_cores_and_a_low_average() {
        // 跑滿、平均時脈 4200／4464 ≈ 94%：降頻
        let hot = [(4464.0, 100.0), (3936.0, 100.0)];
        assert!((throttle_ratio(&hot, 4464.0, false).unwrap() - 4200.0 / 4464.0).abs() < 1e-4);
        // 跑滿、偶爾掉一下但平均仍在 97% 以上：不算
        let blip = [(4464.0, 100.0), (4464.0, 100.0), (4464.0, 100.0), (4240.0, 100.0)];
        assert_eq!(throttle_ratio(&blip, 4464.0, false), None);
        // 時脈低但沒在忙：不算
        assert_eq!(throttle_ratio(&[(1200.0, 20.0)], 4464.0, false), None);
        assert_eq!(throttle_ratio(&[], 4464.0, false), None);
        assert_eq!(throttle_ratio(&hot, 0.0, false), None);
        // 遲滯：平均 97.5% 時，還沒降頻就不算開始，已經在降頻就繼續算
        let edge = [(4352.4, 100.0)];
        assert_eq!(throttle_ratio(&edge, 4464.0, false), None);
        assert!(throttle_ratio(&edge, 4464.0, true).is_some());
        // 回到 98% 以上就結束
        assert_eq!(throttle_ratio(&[(4400.0, 100.0)], 4464.0, true), None);
    }

    #[test]
    fn ring_orders_oldest_first_and_change_rate_keeps_history() {
        let mut rec = Recorder { rings: HashMap::new(), touched: HashSet::new(), len: history_length_for(1) };
        for i in 0..62 {
            rec.push("k".into(), i as f32);
            rec.finish();
        }
        let h = rec.rings["k"].to_vec();
        assert_eq!(h.len(), 62);
        assert_eq!(h[61], 61.0);
        rec.change_rate(1, 2);
        let h = rec.rings["k"].to_vec();
        assert_eq!(h.len(), history_length_for(2));
        assert_eq!(h[h.len() - 1], 61.0);
        // 兩倍頻率下相鄰兩格相隔 0.5 秒：倒數第三格對應 60.0
        assert_eq!(h[h.len() - 3], 60.0);
    }

    #[test]
    fn missing_key_gets_nan() {
        let mut rec = Recorder { rings: HashMap::new(), touched: HashSet::new(), len: 4 };
        rec.push_str("a", 1.0);
        rec.finish();
        let h = rec.finish();
        assert!(h["a"][3].is_nan());
        assert_eq!(h["a"][2], 1.0);
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 Ring、Recorder、change_rate 從 Windows 版 engine.rs 原樣搬來；換頻率不清空、不拉伸時間軸。別改回固定點數。
// 2026-12-10 host_processor_info 的 tick 是 100 Hz：30 次/秒時每核心每次只有約 3 個 tick，單核使用率會跳 0/33/67/100。
//   這是來源的解析度限制；一個 tick 都沒有的那次沿用上一次的值，不是給 0。整體使用率是 10 顆加總，比較平滑。
// 2026-12-10 IOReport 每次讀約 3 ms，30 次/秒全讀時平均 4.3 ms、超過 3 ms 的預算；改成最多約每 0.1 秒讀一次後，
//   cpu_cost 平均約 2 ms（中位數 1 ms，有讀 IOReport 的那次約 5 ms）。時脈、GPU 瓦數、ANE 在 30 次/秒時因此是 0.1 秒一階。
// 2026-12-10 歷史鍵用 push_str：鍵已存在時不配置新字串，30 次/秒時省下大部分的 String 配置。
// #endregion

#[cfg(test)]
mod bench {
    use super::*;
    use std::time::Instant;

    /// 各資料來源各自的耗時（手動跑：cargo test --release -p osview-core bench_parts -- --ignored --nocapture）。
    #[test]
    #[ignore]
    fn bench_parts() {
        if let Ok(q) = std::env::var("QOS") {
            let c = match q.as_str() { "ui" => libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, "in" => libc::qos_class_t::QOS_CLASS_USER_INITIATED, "ut" => libc::qos_class_t::QOS_CLASS_UTILITY, _ => libc::qos_class_t::QOS_CLASS_BACKGROUND };
            unsafe { libc::pthread_set_qos_class_self_np(c, 0) };
        }
        let (info, tables) = crate::static_info::create();
        let si = Arc::new(info);
        let mut e = Engine::new(si.clone(), tables, 30);
        e.prime();
        let mut acc = [0f64; 9];
        let n = 100;
        for _ in 0..n {
            std::thread::sleep(Duration::from_millis(33));
            let t = Instant::now();
            let _ = sys::cpu_ticks();
            acc[0] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = e.reporter.as_mut().unwrap().sample(6, 4);
            acc[1] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = sys::vm_pages();
            let _ = sys::swap_usage();
            let _ = sys::pressure_level();
            acc[2] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = e.disks.sample(None);
            acc[3] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = e.nics.sample();
            acc[4] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = e.gpu.as_ref().unwrap().read();
            acc[5] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = e.rec.finish();
            acc[6] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = sys::load_avg();
            acc[7] += t.elapsed().as_secs_f64();
            let t = Instant::now();
            let _ = e.sample(Instant::now(), None);
            acc[8] += t.elapsed().as_secs_f64();
        }
        let names = ["cpu_ticks", "ioreport", "memory", "disks", "nics", "gpu", "rec.finish", "loadavg", "整個 sample"];
        for (k, v) in names.iter().zip(acc) {
            eprintln!("{k:<12} {:.3} ms", v / n as f64 * 1000.0);
        }
    }
}
