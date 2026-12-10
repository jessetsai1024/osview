//! 取樣器的對外介面與排程：背景取樣執行緒、溫度執行緒、WMI 細節載入執行緒，以及 CPU 溫度可不可讀的狀態檢查。
//! 實際讀資料與組快照在 engine.rs。對應 C# 版 SystemSampler（排程與生命週期的部分）與 MainWindow.UpdateTempHint。

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};

use crate::engine::Engine;
use crate::pawnio::{device_openable, is_elevated};
use crate::sensors::TempHub;
use crate::snapshot::*;

/// CPU 溫度讀不讀得到，以及讀不到的原因；給標題列的提示用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempStatus {
    /// 讀得到（有管理員權限，PawnIO 也在）。
    Available,
    /// 沒有以系統管理員身分執行。
    NotElevated,
    /// 有管理員權限，但 PawnIO 驅動程式沒裝或打不開。
    PawnIoMissing,
}

/// 【行為】檢查目前行程能不能讀 CPU 溫度：先看有沒有提權（權杖的 TokenElevation），再看 PawnIO 裝置
///   （\\?\GLOBALROOT\Device\PawnIO）打不打得開。不載入任何模組，很快。
pub fn cpu_temp_status() -> TempStatus {
    if !is_elevated() {
        TempStatus::NotElevated
    } else if !device_openable() {
        TempStatus::PawnIoMissing
    } else {
        TempStatus::Available
    }
}

/// 【行為】收集所有來源的原始讀值（約需 2 秒，因為速率計數器要取兩次樣），寫到 path（UTF-8，含 BOM）。
///   內容是給人看的診斷文字，章節結構與 C# 版 --probe 相同（環境、CPU 拓撲、PDH、DXGI 介面卡、網路介面卡、WMI），
///   最後多一段感測器（PawnIO 與 NVML 讀到什麼），方便兩版並排對照。檔案已存在時覆寫。
/// 【會失敗】寫檔失敗時回傳 Err；各章節自己的錯誤只記在文字裡，不會讓整個函式失敗。
pub fn probe(path: &Path) -> std::io::Result<()> {
    crate::probe::run(path)
}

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

/// 把系統計時器解析度調到 1 毫秒（timeBeginPeriod），離開範圍時還原；否則等待的粒度是約 15.6 毫秒，
/// 30 次/秒（間隔 33 毫秒）時排程會明顯抖動。
struct TimerResolution;

impl TimerResolution {
    fn new() -> TimerResolution {
        unsafe { timeBeginPeriod(1) };
        TimerResolution
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        unsafe { timeEndPeriod(1) };
    }
}

/// 背景執行緒與 Sampler 共用的狀態；執行緒只持有這個，不持有 Sampler，所以 Sampler 被丟掉時才能觸發停止。
struct Shared {
    static_info: Arc<StaticInfo>,
    requested_rate: AtomicU32,
    latest: Mutex<Option<Arc<Snapshot>>>,
    stop: StopSignal,
    temps: TempHub,
}

/// 【職責】在背景執行緒上依取樣頻率讀所有資料來源，組成不可變的 Snapshot 並發佈；畫面端只呼叫 latest()。
/// 【生命週期】主視窗建一顆（Arc），start() 之後長駐；stop() 或丟掉最後一個 Arc 時停止背景執行緒。
/// 【執行緒】取樣在自己的執行緒；溫度另有一條執行緒每秒更新一次，取樣時只讀它最近的結果、不等它；
///   WMI 細節在第三條短命的背景執行緒載入。所有公開方法都可從任何執行緒呼叫。
/// 【設計備註】快照的 time 是排定的取樣時刻（不是實際完成時刻），相鄰兩份間隔固定，畫面據此等速捲動。
///   溫度（PawnIO 讀 MSR、NVML 讀 GPU）只每秒更新一次：溫度變化慢，而且讀取要改執行緒親和性、比較貴。
pub struct Sampler {
    shared: Arc<Shared>,
    /// 尚未交給取樣執行緒的引擎（new 之後、start 之前，或 sample_once 使用）。
    engine: Mutex<Option<Engine>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    started: AtomicBool,
}

impl Sampler {
    /// 【行為】建立取樣器並當場查好快的靜態資訊（不碰 WMI）；不啟動執行緒，要另外呼叫 start。
    ///   samples_per_second 不在 ALLOWED_RATES 裡時改用 DEFAULT_RATE。
    pub fn new(samples_per_second: u32) -> Arc<Sampler> {
        let rate = if ALLOWED_RATES.contains(&samples_per_second) { samples_per_second } else { DEFAULT_RATE };
        let static_info = Arc::new(StaticInfo::create());
        let shared = Arc::new(Shared {
            static_info: static_info.clone(),
            requested_rate: AtomicU32::new(rate),
            latest: Mutex::new(None),
            stop: StopSignal::new(),
            temps: TempHub::new(),
        });
        let engine = Engine::new(static_info, rate);
        Arc::new(Sampler { shared, engine: Mutex::new(Some(engine)), threads: Mutex::new(Vec::new()), started: AtomicBool::new(false) })
    }

    /// 靜態資訊；細節會在 start 之後由背景補上。
    pub fn static_info(&self) -> Arc<StaticInfo> {
        self.shared.static_info.clone()
    }

    /// 【何時能呼叫】建構之後、stop 之前，只能呼叫一次（第二次呼叫什麼都不做）。
    /// 【行為】啟動取樣執行緒與溫度執行緒，並在背景載入 WMI 細節。
    pub fn start(self: &Arc<Self>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.engine.lock().unwrap().take().unwrap_or_else(|| Engine::new(self.shared.static_info.clone(), self.shared.requested_rate.load(Ordering::Relaxed)));

        // WMI 細節：慢（一到數秒），不 join，載完直接放進 details
        let si = self.shared.static_info.clone();
        let _ = std::thread::Builder::new().name("OSView details".into()).spawn(move || si.load_details());

        let shared = self.shared.clone();
        let sensors = std::thread::Builder::new().name("OSView sensors".into()).spawn(move || run_sensors(shared)).expect("建立溫度執行緒失敗");
        let shared = self.shared.clone();
        let sampler = std::thread::Builder::new().name("OSView sampler".into()).spawn(move || run_sampler(shared, engine)).expect("建立取樣執行緒失敗");
        let mut t = self.threads.lock().unwrap();
        t.push(sampler);
        t.push(sensors);
    }

    /// 最新一份快照；第一次取樣完成前是 None（啟動後約一個取樣間隔）。
    pub fn latest(&self) -> Option<Arc<Snapshot>> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// 目前設定的取樣頻率（每秒次數）；可能還沒生效。
    pub fn samples_per_second(&self) -> u32 {
        self.shared.requested_rate.load(Ordering::Relaxed)
    }

    /// 【行為】設定取樣頻率；下一次取樣前生效，已收集的歷史依時間換算成新頻率的筆數、不清空。
    ///   值不在 ALLOWED_RATES 裡時忽略並回傳 false。
    pub fn set_samples_per_second(&self, rate: u32) -> bool {
        if !ALLOWED_RATES.contains(&rate) {
            return false;
        }
        self.shared.requested_rate.store(rate, Ordering::Relaxed);
        true
    }

    /// 【行為】通知背景執行緒停止，並最多等兩秒讓取樣與溫度執行緒結束（它們會釋放 PDH、PawnIO、NVML）；重複呼叫無害。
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
    /// 【行為】同步跑一次取樣並回傳快照，不經過背景執行緒；第一次呼叫會先暖機一個取樣間隔（速率計數器需要兩筆）。
    ///   呼叫端要自己隔一個取樣間隔再叫，速率才準。溫度若已由 load_everything_now 開好，超過 950 毫秒沒更新就先同步重讀一次；
    ///   沒開過溫度來源時溫度是 None。快照時間是實際取樣時刻。
    pub fn sample_once(&self) -> Arc<Snapshot> {
        let mut g = self.engine.lock().unwrap();
        let engine = g.get_or_insert_with(|| Engine::new(self.shared.static_info.clone(), self.shared.requested_rate.load(Ordering::Relaxed)));
        if !engine.is_ready()
            && engine.init_pdh().is_ok() {
                engine.collect();
                std::thread::sleep(Duration::from_millis(1000 / engine.active_rate() as u64));
            }
        if self.shared.temps.age().is_none_or(|a| a.as_millis() >= 950) {
            self.shared.temps.refresh();
        }
        let temps = self.shared.temps.latest();
        Arc::new(engine.sample(Instant::now(), temps.as_deref()))
    }

    /// 【何時能呼叫】start 之前；給 --dump 模式用，讓它不用等背景工作。
    /// 【行為】同步載入 WMI 細節與溫度感測器（含讀一次溫度）。
    pub fn load_everything_now(&self) {
        self.shared.static_info.load_details();
        self.shared.temps.open(&self.shared.static_info.cpu);
        self.shared.temps.refresh();
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 取樣執行緒本體：依排定時刻等待、換頻率、取樣、發佈。
fn run_sampler(shared: Arc<Shared>, mut engine: Engine) {
    let _timer = TimerResolution::new();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    if engine.init_pdh().is_err() {
        return;
    }
    engine.collect();
    let clock = Instant::now();
    let start = clock;
    let mut next: u64 = 1000 / engine.active_rate() as u64;
    while !shared.stop.is_set() {
        let elapsed = clock.elapsed().as_millis() as u64;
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
        next = (next + interval).max(clock.elapsed().as_millis() as u64 + interval / 2);
        let temps = shared.temps.latest();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.sample(scheduled, temps.as_deref())));
        // 單次取樣失敗（panic）就跳過這一次
        if let Ok(snap) = result {
            *shared.latest.lock().unwrap() = Some(Arc::new(snap));
        }
    }
}

/// 溫度執行緒本體：先開資料來源（可能較慢），之後每秒讀一次。
fn run_sensors(shared: Arc<Shared>) {
    shared.temps.open(&shared.static_info.cpu);
    while !shared.stop.is_set() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.temps.refresh()));
        if shared.stop.wait(Duration::from_secs(1)) {
            break;
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 取樣頻率可在執行中切換（Jesse 指定 30/20/10/5/2/1、預設 2）。歷史保留 60 秒份、換頻率時依時間內插，
//   畫面端用 Snapshot::with_view 切出 60÷倍數 秒來畫。別再改回「固定點數」。（承 C# 版 AI-NOTES）
// 2026-12-10 畫面每隔約一秒頓一下（C# 版曾發生）：原因是溫度更新（LHM 約 115 ms）原本在取樣執行緒上，那次快照晚到。
//   修法：溫度搬到自己的執行緒，快照 time 用排定時刻，Dashboard 固定晚一個間隔顯示。這裡沿用同樣設計。
//   C# 實測背景快照比排定時刻晚 35 ms（平均）、70 ms（最大），PDH collect 本身約 22 ms；30 次/秒（間隔 33 ms）時偶爾仍可能超過一個間隔。
// 2026-12-10 Windows 預設計時器粒度約 15.6 ms，所以取樣執行緒開頭 timeBeginPeriod(1)；需要 windows crate 的 Win32_Media 功能。
// 2026-12-10 Sampler 的背景執行緒只持有 Arc<Shared>、不持有 Sampler，所以丟掉最後一個 Sampler 的 Arc 時 Drop 才會呼叫 stop。
// 2026-12-10 cpu_temp_status 的邏輯對應 C# MainWindow.UpdateTempHint：先看提權、再看 PawnIO 裝置打不打得開。
// #endregion
