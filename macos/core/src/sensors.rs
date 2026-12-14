//! 每秒更新一次的慢速資料：SMC 的溫度、功耗、風扇，系統熱狀態，電池，PMP 的記憶體頻寬，各 App 用量，以及處理程序與執行緒數。
//! 由感測器執行緒讀，取樣執行緒只拿最近一份結果、不等它。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use objc2_foundation::NSProcessInfo;

use crate::avuse;
use crate::battery::BatteryReader;
use crate::bluetooth::{self, BLUETOOTH_INTERVAL};
use crate::displays;
use crate::sleep;
use crate::smart::{self, SMART_INTERVAL};
use crate::wifi;
use crate::pmp::PmpReader;
use crate::ports;
use crate::procs::ProcTracker;
use crate::smc::{Key, Smc};
use crate::sys;
use crate::timemachine::TimeMachineTracker;
use osview_model::{
    AppsSample, AvUsage, TimeMachineInfo, BandwidthSample, BandwidthUnit, BatterySample, BluetoothDevice, DisplayInfo, MediaSample, PortInfo, SmartInfo, TempPair,
    SleepBlocker, ThermalState, WifiInfo,
};

/// 【職責】感測器執行緒某一次讀到的所有慢速資料；讀不到的是 None。
#[derive(Clone, Debug)]
pub(crate) struct SensorReadings {
    /// 這份讀值完成的時刻。
    pub at: Instant,
    /// 效能核心溫度（Tp* 感測器）。
    pub p_temp: Option<TempPair>,
    /// 節能核心溫度（Te* 感測器）。
    pub e_temp: Option<TempPair>,
    /// GPU 溫度（Tg* 感測器）。
    pub gpu_temp: Option<TempPair>,
    /// 記憶體溫度（Tm* 感測器）。
    pub mem_temp: Option<TempPair>,
    /// SSD 溫度（TH0x）。
    pub ssd_temp: Option<f32>,
    /// 整機功耗（瓦，PSTR）。
    pub system_w: Option<f32>,
    /// CPU 功耗（瓦）：SMC 的 PHPS 讀到大於 0 時用它（M5），讀到 0 或沒有這個鍵時改用 PHPC（M4 的 PHPS 永遠是 0）。
    pub cpu_w: Option<f32>,
    /// cpu_w 這次讀的是哪個 SMC 鍵（"PHPS" 或 "PHPC"），每次讀值可能不同；兩個都沒有時 None。
    pub cpu_w_key: Option<&'static str>,
    /// 風扇目前轉速（rpm）；沒有風扇時 None。
    pub fan_rpm: Option<f32>,
    /// 風扇最低轉速（rpm）。
    pub fan_min: Option<f32>,
    /// 風扇最高轉速（rpm）。
    pub fan_max: Option<f32>,
    /// 系統熱狀態。
    pub thermal: ThermalState,
    /// 處理程序數。
    pub processes: Option<u32>,
    /// 執行緒數。
    pub threads: Option<u32>,
    /// 電池（溫度已從 SMC 補上）；沒有電池時 None。
    pub battery: Option<BatterySample>,
    /// Neural Engine 在大量讀寫記憶體的時間比例（%，PMP ANE0 去掉最低一檔，所有晶片都算）；沒有 PMP 或第一次讀時 None。
    pub ane_active_percent: Option<f32>,
    /// 記憶體頻寬（PMP）；沒有 PMP 或第一次讀時 None。
    pub bandwidth: Option<BandwidthSample>,
    /// 各 App 用量；第一次讀時 None。
    pub apps: Option<AppsSample>,
    /// 實體連接埠；讀不到時空的。
    pub ports: Vec<PortInfo>,
    /// 已連線的藍牙裝置（沿用最近一次 system_profiler 的結果，約每 15 秒更新）；還沒讀過或讀不到時 None。
    pub bluetooth: Option<Vec<BluetoothDevice>>,
    /// 媒體引擎（PMP）；沒有 PMP 或第一次讀時 None。
    pub media: Option<MediaSample>,
    /// 螢幕（清單約每 15 秒更新，亮度這次讀的）。
    pub displays: Vec<DisplayInfo>,
    /// 內建 SSD 的 SMART（沿用最近一次，約每分鐘更新）；讀不到時 None。
    pub smart: Option<SmartInfo>,
    /// Wi-Fi 連線狀態；沒連時 None。
    pub wifi: Option<WifiInfo>,
    /// 正在阻止睡眠的 App。
    pub sleep_blockers: Vec<SleepBlocker>,
    /// 麥克風、播放聲音與相機的使用狀況。
    pub av: AvUsage,
    /// 多久沒碰鍵盤滑鼠（秒）；讀不到時 None。
    pub idle_secs: Option<f64>,
    /// Time Machine 狀態；沒設定時 None。
    pub time_machine: Option<TimeMachineInfo>,
}

/// 開好的 SMC 與挑好的鍵。
struct SmcState {
    smc: Smc,
    p: Vec<Key>,
    e: Vec<Key>,
    gpu: Vec<Key>,
    mem: Vec<Key>,
    battery: Vec<Key>,
    ssd: Option<Key>,
    pstr: Option<Key>,
    /// CPU 功耗的兩個候選鍵：PHPS（M5 校正過）與 PHPC（M4 用的）；每次 refresh 依讀值挑。
    phps: Option<Key>,
    phpc: Option<Key>,
    fan: Option<(Key, Option<Key>, Option<Key>)>,
}

/// 【職責】管理 SMC 連線與最近一份慢速讀值。
/// 【生命週期】Sampler 建一個、放在共用狀態裡。open 之後 refresh 才會讀 SMC；沒 open 時 refresh 只讀熱狀態與行程數。
/// 【執行緒】open、refresh 通常在感測器執行緒（或 --dump 時的呼叫端）；latest、age 可從任何執行緒呼叫，
///   不會等 refresh（兩把鎖分開）。
pub(crate) struct SensorHub {
    smc: Mutex<Option<SmcState>>,
    battery: Mutex<Option<BatteryReader>>,
    /// PMP 頻寬訂閱（記憶體頻寬、媒體引擎、Neural Engine 活動時間都從這裡來）。
    pmp: Mutex<Option<PmpReader>>,
    procs: Mutex<ProcTracker>,
    /// Time Machine 狀態快取（tmutil 不是每秒都跑）。
    time_machine: Mutex<TimeMachineTracker>,
    /// 最近一次讀藍牙的時刻與結果。
    bluetooth: Mutex<(Option<Instant>, Option<Vec<BluetoothDevice>>)>,
    /// 最近一次讀螢幕清單的時刻與結果。
    displays: Mutex<(Option<Instant>, Vec<DisplayInfo>)>,
    /// 最近一次讀 SMART 的時刻與結果。
    smart: Mutex<(Option<Instant>, Option<SmartInfo>)>,
    opened: Mutex<bool>,
    latest: Mutex<Option<Arc<SensorReadings>>>,
}

impl SensorHub {
    /// 建立尚未開啟 SMC 的空殼。
    pub fn new() -> SensorHub {
        SensorHub { smc: Mutex::new(None), battery: Mutex::new(None), pmp: Mutex::new(None), procs: Mutex::new(ProcTracker::new()), time_machine: Mutex::new(TimeMachineTracker::new()), bluetooth: Mutex::new((None, None)), displays: Mutex::new((None, Vec::new())), smart: Mutex::new((None, None)), opened: Mutex::new(false), latest: Mutex::new(None) }
    }

    /// 【行為】開 SMC 並列出所有鍵一次，挑出要讀的溫度鍵（Tp、Te、Tg、Tm 開頭、型別 "flt "、當下讀值在 10～130 °C）
    ///   與功耗、風扇、SSD、電池溫度（TB 開頭）鍵，並找電池節點；開 PMP 的頻寬訂閱（訂不到 ane 0 中斷的晶片，ANE 活動量也從這裡拿）。
    ///   約數十到數百毫秒。重複呼叫不做事；
    ///   SMC 連不上時之後的 refresh 只是不讀 SMC（電池照讀）。
    pub fn open(&self) {
        let mut opened = self.opened.lock().unwrap();
        if *opened {
            return;
        }
        *opened = true;
        *self.battery.lock().unwrap() = BatteryReader::open();
        *self.pmp.lock().unwrap() = PmpReader::open();
        let Some(smc) = Smc::open() else { return };
        let names = smc.keys();
        let pick = |prefix: &str| -> Vec<Key> {
            names
                .iter()
                .filter(|n| n.starts_with(prefix))
                .filter_map(|n| smc.key(n))
                .filter(|k| k.kind() == "flt ")
                .filter(|k| smc.read_key(k).is_some_and(|v| (10.0..=130.0).contains(&v)))
                .collect()
        };
        let (p, e, gpu, mem, battery) = (pick("Tp"), pick("Te"), pick("Tg"), pick("Tm"), pick("TB"));
        let fan_count = smc.read("FNum").unwrap_or(0.0) as u32;
        let fan = if fan_count > 0 { smc.key("F0Ac").map(|ac| (ac, smc.key("F0Mn"), smc.key("F0Mx"))) } else { None };
        let state = SmcState {
            ssd: smc.key("TH0x"),
            pstr: smc.key("PSTR"),
            phps: smc.key("PHPS"),
            phpc: smc.key("PHPC"),
            fan,
            p,
            e,
            gpu,
            mem,
            battery,
            smc,
        };
        *self.smc.lock().unwrap() = Some(state);
    }

    /// 【行為】讀一次所有慢速資料並存成最新一份：SMC（已 open 且連得上時）、電池（已 open 且有電池時）、
    ///   熱狀態、處理程序數、執行緒數。
    pub fn refresh(&self) {
        let (thermal, processes, threads) = (thermal_state(), sys::process_count(), sys::thread_count());
        let mut r = SensorReadings {
            at: Instant::now(),
            p_temp: None,
            e_temp: None,
            gpu_temp: None,
            mem_temp: None,
            ssd_temp: None,
            system_w: None,
            cpu_w: None,
            cpu_w_key: None,
            fan_rpm: None,
            fan_min: None,
            fan_max: None,
            thermal,
            processes,
            threads,
            battery: self.battery.lock().unwrap().as_ref().and_then(BatteryReader::read),
            ane_active_percent: None,
            bandwidth: None,
            apps: self.procs.lock().unwrap().sample(),
            ports: ports::read_ports(),
            bluetooth: self.bluetooth_now(),
            media: None,
            displays: self.displays_now(),
            smart: {
                let mut g = self.smart.lock().unwrap();
                if g.0.is_none_or(|t| t.elapsed() >= SMART_INTERVAL) {
                    *g = (Some(Instant::now()), smart::read_smart());
                }
                g.1.clone()
            },
            wifi: wifi::read_wifi(),
            sleep_blockers: sleep::read_sleep_blockers(),
            av: avuse::read_av_usage(),
            idle_secs: sys::idle_seconds(),
            time_machine: self.time_machine.lock().unwrap().read(),
        };
        // 電池的 USB-C 供電清單補上插著的裝置名稱（PortIndex 對上 Port-USB-C@N）
        if let Some(b) = &mut r.battery {
            for p in &mut b.ports {
                let id = format!("Port-USB-C@{}", p.index);
                if let Some(port) = r.ports.iter().find(|q| q.id == id) {
                    p.devices = port.devices.iter().map(|d| d.name.clone()).collect();
                }
            }
        }
        {
            let mut pmp = self.pmp.lock().unwrap();
            if let Some(p) = pmp.as_mut().and_then(PmpReader::sample) {
                r.ane_active_percent = p.ane_active_percent();
                r.media = match (p.active_percent("AVE"), p.active_percent("AVD")) {
                    (Some(encode), Some(decode)) => Some(MediaSample {
                        encode,
                        decode,
                        scaler: p.active_percent("MSR").unwrap_or(0.0),
                        jpeg: p.active_percent("JPEG"),
                    }),
                    _ => None,
                };
                r.bandwidth = p.total_gbps.map(|total_gbps| BandwidthSample {
                    total_gbps,
                    read_gbps: p.read_gbps,
                    write_gbps: p.write_gbps,
                    total_clipped: p.total_clipped,
                    units: p.units.iter().map(|u| BandwidthUnit { name: u.name.clone(), gbps: u.gbps, clipped: u.clipped }).collect(),
                });
            }
        }
        if let Some(s) = self.smc.lock().unwrap().as_ref() {
            let read = |k: &Option<Key>| k.as_ref().and_then(|k| s.smc.read_key(k)).map(|v| v as f32);
            let pair = |keys: &[Key]| -> Option<TempPair> {
                let vals: Vec<f32> =
                    keys.iter().filter_map(|k| s.smc.read_key(k)).map(|v| v as f32).filter(|t| (10.0..=130.0).contains(t)).collect();
                if vals.is_empty() {
                    return None;
                }
                let max = vals.iter().copied().fold(f32::MIN, f32::max);
                Some(TempPair { avg: vals.iter().sum::<f32>() / vals.len() as f32, max })
            };
            r.p_temp = pair(&s.p);
            r.e_temp = pair(&s.e);
            r.gpu_temp = pair(&s.gpu);
            r.mem_temp = pair(&s.mem);
            if let Some(b) = &mut r.battery {
                b.temp = pair(&s.battery).map(|t| t.avg);
            }
            r.ssd_temp = read(&s.ssd).filter(|t| (1.0..=130.0).contains(t));
            r.system_w = read(&s.pstr).filter(|w| *w >= 0.0);
            // PHPS 讀到 0 就當這台沒有用它（M4），改讀 PHPC；PHPC 也沒有時才顯示 PHPS 的 0
            let phps = read(&s.phps).filter(|w| *w >= 0.0);
            let phpc = read(&s.phpc).filter(|w| *w >= 0.0);
            (r.cpu_w, r.cpu_w_key) = match (phps, phpc) {
                (Some(w), _) if w > 0.0 => (Some(w), Some("PHPS")),
                (_, Some(w)) => (Some(w), Some("PHPC")),
                (Some(w), None) => (Some(w), Some("PHPS")),
                (None, None) => (None, s.phps.as_ref().map(|_| "PHPS").or(s.phpc.as_ref().map(|_| "PHPC"))),
            };
            if let Some((ac, mn, mx)) = &s.fan {
                r.fan_rpm = s.smc.read_key(ac).map(|v| v as f32);
                r.fan_min = read(mn);
                r.fan_max = read(mx);
            }
            r.at = Instant::now();
        }
        *self.latest.lock().unwrap() = Some(Arc::new(r));
    }

    /// 藍牙裝置：距上次讀超過 BLUETOOTH_INTERVAL 才重跑 system_profiler（約 0.1 秒），否則沿用上次結果。
    fn bluetooth_now(&self) -> Option<Vec<BluetoothDevice>> {
        let mut g = self.bluetooth.lock().unwrap();
        if g.0.is_none_or(|t| t.elapsed() >= BLUETOOTH_INTERVAL) {
            *g = (Some(Instant::now()), bluetooth::read_bluetooth());
        }
        g.1.clone()
    }

    /// 螢幕：清單距上次讀超過 BLUETOOTH_INTERVAL 才重跑 system_profiler（約 0.15 秒），亮度每次都讀。
    fn displays_now(&self) -> Vec<DisplayInfo> {
        let mut g = self.displays.lock().unwrap();
        if g.0.is_none_or(|t| t.elapsed() >= BLUETOOTH_INTERVAL) {
            let list = displays::read_displays().unwrap_or_default();
            *g = (Some(Instant::now()), list);
        }
        let mut list = g.1.clone();
        displays::fill_brightness(&mut list);
        list
    }

    /// 最近一份讀值；還沒 refresh 過時 None。不會等正在進行的 refresh。
    pub fn latest(&self) -> Option<Arc<SensorReadings>> {
        self.latest.lock().unwrap().clone()
    }

    /// 最近一份讀值有多舊；還沒 refresh 過時 None。
    pub fn age(&self) -> Option<Duration> {
        self.latest.lock().unwrap().as_ref().map(|r| r.at.elapsed())
    }
}

/// NSProcessInfo.processInfo.thermalState；在自己的 autorelease pool 裡呼叫，因為感測器執行緒不是主執行緒、沒有外層 pool。
fn thermal_state() -> ThermalState {
    objc2::rc::autoreleasepool(|_| {
        let s = unsafe { NSProcessInfo::processInfo().thermalState() };
        match s.0 {
            1 => ThermalState::Fair,
            2 => ThermalState::Serious,
            3 => ThermalState::Critical,
            _ => ThermalState::Nominal,
        }
    })
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 M4 Mac mini 實測：Tp 39 個、Te 16 個、Tg 18 個、Tm 3 個感測器落在 10～130 °C；PSTR 是整機（約 16 W 閒置），
//   PHPC 推測是 CPU（閒置約 1.6 W）。PDTR 是 DC 輸入，數字跟 PSTR 對不起來，沒用。
// 2026-12-13 M5（Mac17,3）的 PHPC 不是 CPU：效能核心跑滿時一直約 0.05 W。用忙迴圈校正後改讀 PHPS（＝PZC0）：
//   閒置 0.28，1／4／10 個執行緒時 3.8／11.1／12.7 W，跟那些行程的 ri_energy_nj 合計（2.8／10.2／11.8 W）差 0.5～0.9 W。
//   PP0b 像是只算效能核心叢集（加開節能核心仍停在 8.7）。
// 2026-12-14 M4 Mac mini（Mac16,10）有 PHPS 鍵但永遠 0.000；PHPC 平常／4／10 個忙迴圈時 9.1／19.6／25.9 W，跟著負載動。
//   所以不能用「鍵存在」挑，改成每次看 PHPS 是否大於 0。別改回只看鍵存不存在，M4 會顯示 0 W。
// 2026-12-14 M4 的 PHPC 跟 sudo powermetrics 的「CPU Power」同時逐秒對照（閒置／4／10 個忙迴圈各 10 秒）：
//   PHPC 約 1.4／19.6／24.5 W，powermetrics 約 0.2／17.3／20.3 W。升降時間點一致，但 PHPC 一直偏高
//   （閒置多約 1 W，滿載多一到兩成），猜是多算了 CPU 以外的東西。只有這台的三個點，別拿來做換算公式。
// 2026-12-13 PMP（記憶體頻寬，以及 M5 的 ANE 活動量）在這條執行緒讀：PMP 每讀一次約 12 毫秒，放進取樣執行緒的
//   主訂閱會讓每次 IOReport 從約 4 毫秒變 16 毫秒。所以這些曲線是每秒一格，跟溫度一樣。
// 2026-12-10 SMC 只在這條執行緒讀（列鍵＋每秒約 80 次呼叫）；取樣執行緒絕不碰 SMC，否則 30 次/秒會被拖慢。
// #endregion
