//! 取樣器的對外介面與排程：背景取樣執行緒、每秒一次的感測器執行緒、停止訊號。
//! 實際讀資料與組快照在 engine.rs；慢速資料（SMC、行程數）在 sensors.rs。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::engine::Engine;
use crate::ioreport::FreqTables;
use crate::sensors::SensorHub;
use osview_model::*;

/// 讓執行緒在等待時可以被提前喚醒的停止訊號。
struct StopSignal {
    stopped: Mutex<bool>,
    cv: Condvar,
}

impl StopSignal {
    fn new() -> StopSignal {
        StopSignal { stopped: Mutex::new(false), cv: Condvar::new() }
    }

    fn is_set(&self) -> bool {
        *self.stopped.lock().unwrap()
    }

    fn set(&self) {
        *self.stopped.lock().unwrap() = true;
        self.cv.notify_all();
    }

    /// 最多等 d；被停止訊號提前喚醒（或本來就已停止）回傳 true。
    fn wait(&self, d: Duration) -> bool {
        let g = self.stopped.lock().unwrap();
        let (g, _) = self.cv.wait_timeout_while(g, d, |stopped| !*stopped).unwrap();
        *g
    }
}

/// 背景執行緒與 Sampler 共用的狀態；執行緒只持有這個，不持有 Sampler，所以 Sampler 被丟掉時才能觸發停止。
struct Shared {
    static_info: Arc<StaticInfo>,
    tables: FreqTables,
    requested_rate: AtomicU32,
    latest: Mutex<Option<Arc<Snapshot>>>,
    stop: StopSignal,
    sensors: SensorHub,
}

/// 【職責】在背景執行緒上依取樣頻率讀所有快速資料來源，組成不可變的 Snapshot 並發佈；畫面端只呼叫 latest()。
/// 【生命週期】主程式建一顆（Arc），start() 之後長駐；stop() 或丟掉最後一個 Arc 時停止背景執行緒。
/// 【執行緒】取樣在自己的執行緒；SMC 溫度、功耗、風扇、熱狀態、行程數另有一條感測器執行緒每秒更新一次，
///   取樣時只讀它最近的結果、不等它。所有公開方法都可從任何執行緒呼叫。
/// 【設計備註】快照的 time 是排定的取樣時刻（不是實際完成時刻），相鄰兩份間隔固定，畫面據此等速捲動。
///   溫度與功耗只每秒更新一次：變化慢，而且 SMC 一次要讀幾十個鍵，放在取樣執行緒上會拖慢 30 次/秒的取樣。
pub struct Sampler {
    shared: Arc<Shared>,
    /// 尚未交給取樣執行緒的引擎（new 之後、start 之前，或 sample_once 使用）。
    engine: Mutex<Option<Engine>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    started: AtomicBool,
}

impl Sampler {
    /// 【行為】建立取樣器並當場查好靜態資訊（晶片、機型、時脈表等，約數毫秒）；不啟動執行緒，要另外呼叫 start。
    ///   samples_per_second 不在 ALLOWED_RATES 裡時改用 DEFAULT_RATE。
    pub fn new(samples_per_second: u32) -> Arc<Sampler> {
        let rate = if ALLOWED_RATES.contains(&samples_per_second) { samples_per_second } else { DEFAULT_RATE };
        let (info, tables) = crate::static_info::create();
        let static_info = Arc::new(info);
        let shared = Arc::new(Shared {
            static_info,
            tables,
            requested_rate: AtomicU32::new(rate),
            latest: Mutex::new(None),
            stop: StopSignal::new(),
            sensors: SensorHub::new(),
        });
        Arc::new(Sampler { shared, engine: Mutex::new(None), threads: Mutex::new(Vec::new()), started: AtomicBool::new(false) })
    }

    /// 靜態資訊（建構時已查好，之後不變）。
    pub fn static_info(&self) -> Arc<StaticInfo> {
        self.shared.static_info.clone()
    }

    /// 【何時能呼叫】建構之後、stop 之前；第二次（含之後）呼叫什麼都不做。
    /// 【行為】啟動取樣執行緒與感測器執行緒（感測器執行緒先開 SMC，之後每秒讀一次）。
    ///   第一份快照約在一個取樣間隔後出現在 latest()；溫度等欄位在感測器第一次讀完前是 None。
    pub fn start(self: &Arc<Self>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.engine.lock().unwrap().take().unwrap_or_else(|| self.new_engine());
        let shared = self.shared.clone();
        let sensors =
            std::thread::Builder::new().name("OSView sensors".into()).spawn(move || run_sensors(shared)).expect("建立感測器執行緒失敗");
        let shared = self.shared.clone();
        let sampler =
            std::thread::Builder::new().name("OSView sampler".into()).spawn(move || run_sampler(shared, engine)).expect("建立取樣執行緒失敗");
        let mut t = self.threads.lock().unwrap();
        t.push(sampler);
        t.push(sensors);
    }

    /// 最新一份快照；第一次取樣完成前是 None（啟動後約一個取樣間隔）。
    pub fn latest(&self) -> Option<Arc<Snapshot>> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// 目前設定的取樣頻率（每秒次數）；可能還沒生效（下一次取樣前才換）。
    pub fn samples_per_second(&self) -> u32 {
        self.shared.requested_rate.load(Ordering::Relaxed)
    }

    /// 【行為】設定取樣頻率；下一次取樣前生效，已收集的歷史依時間換算成新頻率的筆數、不清空。
    ///   值不在 ALLOWED_RATES 裡時忽略並回傳 false，否則回傳 true。
    pub fn set_samples_per_second(&self, rate: u32) -> bool {
        if !ALLOWED_RATES.contains(&rate) {
            return false;
        }
        self.shared.requested_rate.store(rate, Ordering::Relaxed);
        true
    }

    /// 【行為】通知背景執行緒停止，並最多等兩秒讓取樣與感測器執行緒結束（它們會釋放 IOReport 訂閱與 SMC 連線）；
    ///   超過兩秒還沒結束的執行緒就不等了（不 join）。重複呼叫無害；Drop 時也會呼叫。
    pub fn stop(&self) {
        self.shared.stop.set();
        let handles: Vec<_> = std::mem::take(&mut *self.threads.lock().unwrap());
        let deadline = Instant::now() + Duration::from_secs(2);
        for h in handles {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }

    /// 【何時能呼叫】不要和 start 混用；給 --dump 這類一次性模式用。
    /// 【行為】同步跑一次取樣並回傳快照，不經過背景執行緒。第一次呼叫會先讀一次基準、睡一個取樣間隔再取樣
    ///   （速率型來源需要兩筆）；之後的呼叫不睡，呼叫端要自己隔一個取樣間隔再叫，速率才準。
    ///   慢速資料：最近一份超過 950 毫秒就先同步重讀一次；SMC 只有在 load_everything_now 開過之後才會讀，
    ///   沒開過時溫度、功耗、風扇是 None，行程數與熱狀態照常有值。快照時間是實際取樣時刻。
    pub fn sample_once(&self) -> Arc<Snapshot> {
        let mut g = self.engine.lock().unwrap();
        let engine = g.get_or_insert_with(|| self.new_engine());
        if !engine.is_primed() {
            engine.prime();
            std::thread::sleep(Duration::from_millis(1000 / engine.active_rate() as u64));
        }
        if self.shared.sensors.age().is_none_or(|a| a.as_millis() >= 950) {
            self.shared.sensors.refresh();
        }
        let sensors = self.shared.sensors.latest();
        Arc::new(engine.sample(Instant::now(), sensors.as_deref()))
    }

    /// 【何時能呼叫】start 之前；給 --dump 模式用，讓它不用等背景執行緒。
    /// 【行為】同步開好 SMC（列鍵、挑感測器）並讀一次所有慢速資料；約數十到數百毫秒。之後 sample_once 就有溫度與功耗。
    pub fn load_everything_now(&self) {
        self.shared.sensors.open();
        self.shared.sensors.refresh();
    }

    fn new_engine(&self) -> Engine {
        Engine::new(self.shared.static_info.clone(), self.shared.tables.clone(), self.shared.requested_rate.load(Ordering::Relaxed))
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 取樣執行緒本體：依排定時刻等待、換頻率、取樣、發佈。
fn run_sampler(shared: Arc<Shared>, mut engine: Engine) {
    unsafe {
        let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0);
    }
    engine.prime();
    let start = Instant::now();
    let mut next: u64 = 1000 / engine.active_rate() as u64;
    while !shared.stop.is_set() {
        let elapsed = start.elapsed().as_millis() as u64;
        if next > elapsed && shared.stop.wait(Duration::from_millis(next - elapsed)) {
            break;
        }
        // 快照時間用排定的時刻而不是實際完成的時刻：取樣耗時有快有慢，用排定時刻畫面捲動才會等速
        let scheduled = start + Duration::from_millis(next);
        let requested = shared.requested_rate.load(Ordering::Relaxed);
        if requested != engine.active_rate() {
            engine.change_rate(requested);
        }
        let interval = 1000 / engine.active_rate() as u64;
        // 落後太多（例如休眠喚醒）就重新對齊，不要連續補跑
        next = (next + interval).max(start.elapsed().as_millis() as u64 + interval / 2);
        let sensors = shared.sensors.latest();
        let result = objc2::rc::autoreleasepool(|_| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.sample(scheduled, sensors.as_deref())))
        });
        // 單次取樣失敗（panic）就跳過這一次
        if let Ok(snap) = result {
            *shared.latest.lock().unwrap() = Some(Arc::new(snap));
        }
    }
}

/// 感測器執行緒本體：先開 SMC（列鍵約數十毫秒），之後每秒讀一次。
fn run_sensors(shared: Arc<Shared>) {
    shared.sensors.open();
    while !shared.stop.is_set() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.sensors.refresh()));
        if shared.stop.wait(Duration::from_secs(1)) {
            break;
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 架構照 Windows 版 sampler.rs：快照 time 用排定時刻、溫度另開執行緒每秒一次（C# 版曾因溫度在取樣執行緒上
//   而每秒頓一下）。Mac 的計時器粒度本來就細，不需要 Windows 的 timeBeginPeriod。
// 2026-12-10 背景執行緒只持有 Arc<Shared>、不持有 Sampler，所以丟掉最後一個 Sampler 的 Arc 時 Drop 才會呼叫 stop。
// 2026-12-10 Engine 在取樣執行緒裡建立的話會晚一點才有第一份；現在是 start 時在呼叫端建好（IOReport 訂閱約數毫秒）再搬過去，
//   所以 Engine 要 Send（Reporter、IoObject 都標了 unsafe impl Send）。
// #endregion
