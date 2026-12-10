//! 取樣引擎：持有 PDH 查詢與歷史環狀緩衝區，一次呼叫 sample 就讀完所有資料來源、組出一份 Snapshot。
//! 不含執行緒與排程（那在 sampler.rs）。對應 C# 版 SystemSampler 裡的 InitPdh、Sample*、ChangeRate 與 Ring。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::nics::{list_adapters, AdapterInfo};
use crate::pdh::{PdhCounter, PdhQuery};
use crate::sensors::TempReadings;
use crate::snapshot::*;
use crate::static_info::memory_status;

/// 引擎偏好的 GPU 引擎顯示順序；畫面最多取前四種有資料的。
const ENGINE_PREFERENCE: [&str; 6] = ["3D", "Copy", "VideoEncode", "VideoDecode", "VideoProcessing", "Compute"];

/// 網路介面卡對應表多久重新整理一次。
const NIC_REFRESH: Duration = Duration::from_secs(10);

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

/// 所有 PDH 計數器；加不進去（這台電腦沒有該計數器）的是 None。
#[derive(Default)]
struct Counters {
    cpu_util: Option<PdhCounter>,
    cpu_perf: Option<PdhCounter>,
    cpu_freq: Option<PdhCounter>,
    procs: Option<PdhCounter>,
    threads: Option<PdhCounter>,
    handles: Option<PdhCounter>,
    committed: Option<PdhCounter>,
    commit_limit: Option<PdhCounter>,
    modified: Option<PdhCounter>,
    standby_core: Option<PdhCounter>,
    standby_normal: Option<PdhCounter>,
    standby_reserve: Option<PdhCounter>,
    free_zero: Option<PdhCounter>,
    pool_paged: Option<PdhCounter>,
    pool_non_paged: Option<PdhCounter>,
    disk_idle: Option<PdhCounter>,
    disk_resp: Option<PdhCounter>,
    disk_read: Option<PdhCounter>,
    disk_write: Option<PdhCounter>,
    net_sent: Option<PdhCounter>,
    net_recv: Option<PdhCounter>,
    gpu_engine: Option<PdhCounter>,
    gpu_ded: Option<PdhCounter>,
    gpu_shared: Option<PdhCounter>,
}

fn arr(c: &mut Option<PdhCounter>, no_cap_100: bool) -> Vec<(String, f64)> {
    c.as_mut().map(|c| c.read_array(no_cap_100)).unwrap_or_default()
}

fn single(c: &Option<PdhCounter>, no_cap_100: bool) -> Option<f64> {
    c.as_ref().and_then(|c| c.read_single(no_cap_100))
}

fn single_u64(c: &Option<PdhCounter>) -> u64 {
    single(c, false).unwrap_or(0.0) as u64
}

/// 【職責】取樣引擎：持有 PDH 查詢、歷史環狀緩衝區與網路介面卡對應表，每次 sample 讀完所有 PDH 與系統呼叫來源，組成 Snapshot。
/// 【生命週期】由 Sampler 建立；init_pdh 之後才能 sample。換頻率時由呼叫端呼叫 change_rate。
/// 【執行緒】不是執行緒安全的；同一時間只能由一條執行緒用（取樣執行緒，或 sample_once 的呼叫端）。
/// 【設計備註】溫度不在這裡讀：呼叫端把溫度執行緒最近的讀值傳進 sample。
pub(crate) struct Engine {
    static_info: Arc<StaticInfo>,
    active_rate: u32,
    query: Option<PdhQuery>,
    counters: Counters,
    rec: Recorder,
    nics: HashMap<String, AdapterInfo>,
    nics_refreshed: Option<Instant>,
}

impl Engine {
    /// 建立尚未開啟 PDH 的引擎；rate 是起始取樣頻率（必須是允許值）。
    pub fn new(static_info: Arc<StaticInfo>, rate: u32) -> Engine {
        Engine {
            static_info,
            active_rate: rate,
            query: None,
            counters: Counters::default(),
            rec: Recorder { rings: HashMap::new(), touched: HashSet::new(), len: history_length_for(rate) },
            nics: HashMap::new(),
            nics_refreshed: None,
        }
    }

    /// 目前生效的取樣頻率。
    pub fn active_rate(&self) -> u32 {
        self.active_rate
    }

    /// PDH 是否已經開好。
    pub fn is_ready(&self) -> bool {
        self.query.is_some()
    }

    /// 【行為】開 PDH 查詢並加入所有計數器（英文路徑）；不存在的計數器維持 None。
    /// 【會失敗】PDH 查詢開不起來時回傳 Err。
    pub fn init_pdh(&mut self) -> Result<(), String> {
        let q = PdhQuery::new()?;
        let c = &mut self.counters;
        c.cpu_util = q.try_add(r"\Processor Information(*)\% Processor Utility");
        c.cpu_perf = q.try_add(r"\Processor Information(_Total)\% Processor Performance");
        c.cpu_freq = q.try_add(r"\Processor Information(*)\Processor Frequency");
        c.procs = q.try_add(r"\System\Processes");
        c.threads = q.try_add(r"\System\Threads");
        c.handles = q.try_add(r"\Process(_Total)\Handle Count");
        c.committed = q.try_add(r"\Memory\Committed Bytes");
        c.commit_limit = q.try_add(r"\Memory\Commit Limit");
        c.modified = q.try_add(r"\Memory\Modified Page List Bytes");
        c.standby_core = q.try_add(r"\Memory\Standby Cache Core Bytes");
        c.standby_normal = q.try_add(r"\Memory\Standby Cache Normal Priority Bytes");
        c.standby_reserve = q.try_add(r"\Memory\Standby Cache Reserve Bytes");
        c.free_zero = q.try_add(r"\Memory\Free & Zero Page List Bytes");
        c.pool_paged = q.try_add(r"\Memory\Pool Paged Bytes");
        c.pool_non_paged = q.try_add(r"\Memory\Pool Nonpaged Bytes");
        c.disk_idle = q.try_add(r"\PhysicalDisk(*)\% Idle Time");
        c.disk_resp = q.try_add(r"\PhysicalDisk(*)\Avg. Disk sec/Transfer");
        c.disk_read = q.try_add(r"\PhysicalDisk(*)\Disk Read Bytes/sec");
        c.disk_write = q.try_add(r"\PhysicalDisk(*)\Disk Write Bytes/sec");
        c.net_sent = q.try_add(r"\Network Interface(*)\Bytes Sent/sec");
        c.net_recv = q.try_add(r"\Network Interface(*)\Bytes Received/sec");
        c.gpu_engine = q.try_add(r"\GPU Engine(*)\Utilization Percentage");
        c.gpu_ded = q.try_add(r"\GPU Adapter Memory(*)\Dedicated Usage");
        c.gpu_shared = q.try_add(r"\GPU Adapter Memory(*)\Shared Usage");
        self.query = Some(q);
        Ok(())
    }

    /// 【行為】收集一筆 PDH 資料（速率計數器要兩筆才有值）；尚未 init_pdh 回傳 false。
    pub fn collect(&self) -> bool {
        self.query.as_ref().is_some_and(|q| q.collect())
    }

    /// 【行為】把取樣頻率換成 rate：歷史依時間重新取樣，不清空。
    pub fn change_rate(&mut self, rate: u32) {
        if rate == self.active_rate {
            return;
        }
        self.rec.change_rate(self.active_rate, rate);
        self.active_rate = rate;
    }

    /// 【何時能呼叫】init_pdh 之後。
    /// 【行為】收集一筆資料、讀所有來源，組成以 time 為時間的快照；temps 是溫度執行緒最近的讀值（沒有就是 None）。
    pub fn sample(&mut self, time: Instant, temps: Option<&TempReadings>) -> Snapshot {
        if let Some(q) = &self.query {
            q.collect();
        }
        let si = self.static_info.clone();
        let cpu = sample_cpu(&mut self.counters, &mut self.rec, &si, temps);
        let memory = sample_memory(&mut self.counters, &mut self.rec);
        let disks = sample_disks(&mut self.counters, &mut self.rec);
        let nics = sample_nics(&mut self.counters, &mut self.rec, &mut self.nics, &mut self.nics_refreshed);
        let (gpus, npu) = sample_gpus(&mut self.counters, &mut self.rec, &si, temps);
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
            gpus,
            npu,
            history: Arc::new(history),
        }
    }
}

fn sample_cpu(c: &mut Counters, rec: &mut Recorder, si: &StaticInfo, temps: Option<&TempReadings>) -> CpuSample {
    let topo = &si.cpu;
    let mut per_lp: HashMap<u32, f32> = HashMap::new();
    let mut total = 0f32;
    for (inst, v) in arr(&mut c.cpu_util, true) {
        let val = v.clamp(0.0, 100.0) as f32;
        if inst == "_Total" {
            total = val;
            continue;
        }
        let Some(comma) = inst.find(',') else { continue };
        let lp = &inst[comma + 1..];
        if lp == "_Total" {
            continue;
        }
        if let Ok(idx) = lp.parse::<u32>() {
            per_lp.insert(idx, val);
        }
    }
    let mut per_core = vec![0f32; topo.cores.len()];
    for (i, core) in topo.cores.iter().enumerate() {
        let lps = &core.logical_processors;
        per_core[i] = if lps.is_empty() {
            0.0
        } else {
            lps.iter().map(|lp| per_lp.get(lp).copied().unwrap_or(0.0)).sum::<f32>() / lps.len() as f32
        };
        rec.push(keys::cpu_core(i), per_core[i]);
    }
    rec.push(keys::CPU_TOTAL.to_string(), total);

    let (mut total_freq, mut max_freq) = (0f64, 0f64);
    for (inst, v) in arr(&mut c.cpu_freq, false) {
        if inst == "_Total" {
            total_freq = v;
        } else if !inst.ends_with("_Total") {
            max_freq = max_freq.max(v);
        }
    }
    if max_freq > 0.0 {
        si.set_base_ghz(max_freq / 1000.0);
    }
    let perf = single(&c.cpu_perf, true).unwrap_or(100.0);
    let speed = total_freq * perf / 100.0 / 1000.0;

    let (package_temp, core_temps) = match temps {
        Some(t) => {
            let mut cores = t.cores.clone();
            cores.resize(topo.cores.len(), None);
            (t.package, cores)
        }
        None => (None, vec![None; topo.cores.len()]),
    };
    CpuSample {
        total,
        per_core,
        speed_ghz: speed,
        processes: single(&c.procs, false).unwrap_or(0.0) as u32,
        threads: single(&c.threads, false).unwrap_or(0.0) as u32,
        handles: single(&c.handles, false).unwrap_or(0.0) as u32,
        uptime: Duration::from_millis(unsafe { GetTickCount64() }),
        package_temp,
        core_temps,
    }
}

fn sample_memory(c: &mut Counters, rec: &mut Recorder) -> MemorySample {
    let (total, avail) = memory_status();
    let modified = single_u64(&c.modified);
    let standby = single_u64(&c.standby_core) + single_u64(&c.standby_normal) + single_u64(&c.standby_reserve);
    let m = MemorySample {
        total,
        in_use: total.saturating_sub(avail).saturating_sub(modified),
        available: avail,
        committed: single_u64(&c.committed),
        commit_limit: single_u64(&c.commit_limit),
        cached: standby + modified,
        modified,
        standby,
        free: single_u64(&c.free_zero),
        paged_pool: single_u64(&c.pool_paged),
        non_paged_pool: single_u64(&c.pool_non_paged),
    };
    rec.push(keys::MEMORY_PERCENT.to_string(), m.percent());
    m
}

fn instance_map(c: &mut Option<PdhCounter>) -> HashMap<String, f64> {
    arr(c, true).into_iter().filter(|(i, _)| i != "_Total").collect()
}

fn sample_disks(c: &mut Counters, rec: &mut Recorder) -> Vec<DiskSample> {
    let idle: Vec<(String, f64)> = arr(&mut c.disk_idle, true).into_iter().filter(|(i, _)| i != "_Total").collect();
    let resp = instance_map(&mut c.disk_resp);
    let read = instance_map(&mut c.disk_read);
    let write = instance_map(&mut c.disk_write);
    let mut list = Vec::new();
    for (inst, idle_v) in &idle {
        let space = inst.find(' ');
        let head = space.map_or(inst.as_str(), |s| &inst[..s]);
        let Ok(index) = head.parse::<u32>() else { continue };
        let letters = space.map_or("", |s| inst[s + 1..].trim()).to_string();
        let d = DiskSample {
            index,
            letters,
            active: (100.0 - idle_v).clamp(0.0, 100.0) as f32,
            avg_response_ms: resp.get(inst).copied().unwrap_or(0.0) * 1000.0,
            read_bps: read.get(inst).copied().unwrap_or(0.0),
            write_bps: write.get(inst).copied().unwrap_or(0.0),
        };
        rec.push(keys::disk_active(index), d.active);
        rec.push(keys::disk_read(index), d.read_bps as f32);
        rec.push(keys::disk_write(index), d.write_bps as f32);
        list.push(d);
    }
    list.sort_by_key(|d| d.index);
    list
}

fn sample_nics(
    c: &mut Counters,
    rec: &mut Recorder,
    map: &mut HashMap<String, AdapterInfo>,
    refreshed: &mut Option<Instant>,
) -> Vec<NicSample> {
    if refreshed.is_none_or(|t| t.elapsed() > NIC_REFRESH) {
        *refreshed = Some(Instant::now());
        let mut fresh = HashMap::new();
        for a in list_adapters() {
            // 多張卡同名時以第一張為準（C# 版 TryAdd）
            fresh.entry(a.pdh_name()).or_insert(a);
        }
        *map = fresh;
    }
    let sent: HashMap<String, f64> = arr(&mut c.net_sent, false).into_iter().collect();
    let mut list = Vec::new();
    for (inst, recv) in arr(&mut c.net_recv, false) {
        let Some(nic) = map.get(&inst) else { continue };
        if !nic.is_up() {
            continue;
        }
        let s = NicSample {
            key: inst.clone(),
            name: nic.name.clone(),
            description: nic.description.clone(),
            kind: nic.kind(),
            send_bps: sent.get(&inst).copied().unwrap_or(0.0),
            recv_bps: recv,
            ipv4: nic.ipv4.clone(),
            ipv6: nic.ipv6.clone(),
            link_speed: nic.link_speed(),
        };
        rec.push(keys::nic_send(&inst), s.send_bps as f32);
        rec.push(keys::nic_recv(&inst), s.recv_bps as f32);
        list.push(s);
    }
    // 穩定排序：同一種類維持 PDH 的順序
    list.sort_by_key(|n| n.kind as u8);
    list
}

/// 把 GPU Adapter Memory 的執行個體（luid_0x…_0x…_phys_0）整理成 LUID → 位元組數。
fn mem_map(c: &mut Option<PdhCounter>) -> HashMap<String, f64> {
    let mut d = HashMap::new();
    for (inst, v) in arr(c, false) {
        let key = match inst.find("_phys") {
            Some(p) if p > 0 => inst[..p].to_string(),
            _ => inst,
        };
        d.insert(key, v);
    }
    d
}

fn sample_gpus(c: &mut Counters, rec: &mut Recorder, si: &StaticInfo, temps: Option<&TempReadings>) -> (Vec<GpuSample>, Option<NpuSample>) {
    // 先把每個行程的執行個體加總到（LUID, 引擎編號）
    let mut per_engine: HashMap<(String, i32), (String, f64)> = HashMap::new();
    for (inst, v) in arr(&mut c.gpu_engine, true) {
        let Some((luid, eng, etype)) = parse_engine(&inst) else { continue };
        per_engine
            .entry((luid, eng))
            .and_modify(|cur| cur.1 += v)
            .or_insert((etype, v));
    }
    let ded = mem_map(&mut c.gpu_ded);
    let shared = mem_map(&mut c.gpu_shared);

    // 每個 LUID：各引擎種類取最大值；整體使用率取所有引擎中的最大值
    let mut by_luid: HashMap<String, HashMap<String, f32>> = HashMap::new();
    for ((luid, _), (etype, sum)) in &per_engine {
        let types = by_luid.entry(luid.clone()).or_default();
        if etype.is_empty() {
            continue;
        }
        let v = sum.clamp(0.0, 100.0) as f32;
        let e = types.entry(etype.clone()).or_insert(v);
        if v > *e {
            *e = v;
        }
    }
    let max_of = |types: &HashMap<String, f32>| types.values().copied().fold(0f32, f32::max);

    let mut gpus = Vec::new();
    for info in &si.gpus {
        let empty = HashMap::new();
        let types = by_luid.get(&info.luid).unwrap_or(&empty);
        let usage = max_of(types);
        let engines: Vec<EngineSample> = ENGINE_PREFERENCE
            .iter()
            .filter(|t| types.contains_key(**t))
            .take(4)
            .map(|t| EngineSample { engine_type: t.to_string(), usage: types[*t] })
            .collect();
        for e in &engines {
            rec.push(keys::gpu_engine(info.index, &e.engine_type), e.usage);
        }
        let d = ded.get(&info.luid).copied().unwrap_or(0.0) as u64;
        let s = shared.get(&info.luid).copied().unwrap_or(0.0) as u64;
        rec.push(keys::gpu_usage(info.index), usage);
        rec.push(keys::gpu_dedicated(info.index), d as f32);
        rec.push(keys::gpu_shared(info.index), s as f32);
        gpus.push(GpuSample {
            index: info.index,
            luid: info.luid.clone(),
            name: info.name.clone(),
            usage,
            engines,
            dedicated_used: d,
            shared_used: s,
            temp: temps.and_then(|t| t.gpu_temp(&info.name)),
        });
    }

    // NPU：出現在 GPU 計數器、卻不在 DXGI 列舉裡的 LUID（多個時取字串序最小的）
    let npu_luid = by_luid.keys().filter(|l| !si.all_dxgi_luids.contains(*l)).min().cloned();
    let npu = npu_luid.map(|luid| {
        let usage = max_of(&by_luid[&luid]);
        let s = shared.get(&luid).copied().unwrap_or(0.0) as u64;
        rec.push(keys::NPU_USAGE.to_string(), usage);
        rec.push(keys::NPU_SHARED.to_string(), s as f32);
        let name = si.details.get().and_then(|d| d.npu_name.clone()).unwrap_or_else(|| "NPU".to_string());
        NpuSample { luid, name, usage, shared_used: s }
    });
    (gpus, npu)
}

/// 解析 pid_X_luid_0x..._0x..._phys_0_eng_N_engtype_T，回傳（LUID 鍵, 引擎編號, 引擎種類）；不符合格式回傳 None。
pub(crate) fn parse_engine(inst: &str) -> Option<(String, i32, String)> {
    let l = inst.find("luid_")?;
    let p = inst.find("_phys_")?;
    let e = inst.find("_eng_")?;
    let t = inst.find("_engtype_")?;
    if p < l || e < p || t < e || e + 5 > t {
        return None;
    }
    let luid = inst[l..p].to_string();
    let eng = inst[e + 5..t].parse::<i32>().ok()?;
    let etype = inst[t + 9..].to_string();
    Some((luid, eng, etype))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_engine_accepts_pdh_instance_name() {
        let r = parse_engine("pid_1234_luid_0x00000000_0x000167E2_phys_0_eng_5_engtype_Copy").unwrap();
        assert_eq!(r, ("luid_0x00000000_0x000167E2".to_string(), 5, "Copy".to_string()));
        assert!(parse_engine("garbage").is_none());
        assert_eq!(parse_engine("luid_0x0_0x1_phys_0_eng_7_engtype_").unwrap().2, "");
    }

    #[test]
    fn ring_orders_oldest_first_and_change_rate_keeps_history() {
        let mut rec = Recorder { rings: HashMap::new(), touched: HashSet::new(), len: history_length_for(1) };
        for i in 0..62 {
            rec.push("k".into(), i as f32);
            rec.finish();
        }
        let h = rec.finish_snapshot_for_test("k");
        assert_eq!(h.len(), 62);
        assert_eq!(h[61], 61.0);
        rec.change_rate(1, 2);
        let h = rec.rings["k"].to_vec();
        assert_eq!(h.len(), history_length_for(2));
        assert_eq!(h[h.len() - 1], 61.0);
        // 兩倍頻率下相鄰兩格相隔 0.5 秒：倒數第三格對應 60.0
        assert_eq!(h[h.len() - 3], 60.0);
        assert!(h[0..10].iter().all(|v| v.is_nan()) || h[0] >= 0.0);
    }

    impl Recorder {
        fn finish_snapshot_for_test(&self, key: &str) -> Vec<f32> {
            self.rings[key].to_vec()
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 GPU Engine 以「行程」為執行個體：先依（LUID, 引擎編號）加總所有行程，再每種引擎類型取最大值；整體使用率取所有類型的最大值。
//   引擎編號要保留到加總這一步，否則同類型的多個引擎（例如兩個 Copy）會被錯誤相加。
// 2026-12-10 NPU（Intel AI Boost）不在 DXGI 列舉裡，只以「GPU 計數器裡有、DXGI 沒有」的 LUID 辨認；比對用 all_dxgi_luids（含軟體轉譯器），
//   否則 Basic Render Driver 會被誤認成 NPU。
// 2026-12-10 速度＝_Total 的 Processor Frequency × % Processor Performance；基頻 BaseGHz＝各邏輯處理器 Processor Frequency 的最大值（本機 P 核 4200 → 4.2）。
//   % Processor Utility 與 % Processor Performance 要 NOCAP100（會超過 100）。工作管理員實際公式未公開，這是近似值。
// 2026-12-10 PDH 速率計數器第一筆無效，所以 init_pdh 後要先 collect 一次、等一個間隔再 sample。
// 2026-12-10 歷史換頻率：不清空、不拉伸時間軸；新格 j 對應「距今 (新長度-1-j)/新頻率 秒」，舊陣列線性內插，pos<0 補 NaN。
// 2026-12-10 C# 的 NIC 排序是不穩定排序（List.Sort），這裡用穩定排序；同一種類的相對順序可能與 C# 不同，但本機只有一張連線中的網卡。
// #endregion
