//! PDH（效能計數器）的薄包裝：加英文路徑的計數器、一次收集、再逐一讀值。對應 C# 版 Native/PdhQuery.cs。

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA,
    PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA,
};

/// 百分比類計數器不要截在 100（% Processor Utility 會超過 100）。
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;

/// 【職責】包一個 PDH 查詢：加英文路徑的計數器、一次收集、再逐一讀值。
/// 【生命週期】由取樣端建立並持有；drop 時關閉查詢，之後不可再用。
/// 【執行緒】同一顆查詢同一時間只能由一條執行緒用（OSView 裡是取樣執行緒，或 sample_once 的呼叫端）；
///   型別標成 Send 讓它能隨取樣引擎搬到取樣執行緒，但不是 Sync。
/// 【設計備註】一律用 PdhAddEnglishCounterW，因為這台 Windows 是中文語系，在地化的計數器路徑會對不上。
///   速率類計數器（每秒位元組、使用率）至少要兩次 collect 才有值；第一次讀會拿到無效狀態，會被略過。
pub struct PdhQuery {
    handle: PDH_HQUERY,
}

// 查詢控制代碼沒有執行緒親和性，只是同一時間不能兩條執行緒同時用；引擎的所有權轉移符合這個條件。
unsafe impl Send for PdhQuery {}

impl PdhQuery {
    /// 【行為】開啟一個空的 PDH 查詢。
    /// 【會失敗】PDH 開啟失敗時回傳 Err，內容是 PDH 錯誤碼（十六進位字串）。
    pub fn new() -> Result<PdhQuery, String> {
        let mut handle = PDH_HQUERY::default();
        let rc = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) };
        if rc != 0 {
            return Err(format!("PdhOpenQuery 失敗：0x{rc:08X}"));
        }
        Ok(PdhQuery { handle })
    }

    /// 【行為】以英文路徑加入一個計數器（可含 (*) 萬用字元），回傳之後讀值用的 PdhCounter。
    ///   路徑在這台電腦不存在時回傳 None，讓呼叫端把該項資料當成「不支援」。
    pub fn try_add(&self, english_path: &str) -> Option<PdhCounter> {
        let mut counter = PDH_HCOUNTER::default();
        let path = HSTRING::from(english_path);
        let rc = unsafe { PdhAddEnglishCounterW(self.handle, &path, 0, &mut counter) };
        (rc == 0).then(|| PdhCounter { handle: counter, buffer: Vec::new() })
    }

    /// 【行為】收集一筆資料；成功回傳 true。之後各 PdhCounter 讀到的就是這一筆。
    pub fn collect(&self) -> bool {
        unsafe { PdhCollectQueryData(self.handle) == 0 }
    }
}

impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.handle) };
    }
}

/// 【職責】PdhQuery 裡的一個計數器；負責把最近一次 collect 的值讀出來。
/// 【生命週期】由 PdhQuery::try_add 建立，跟著所屬查詢一起失效（所屬查詢 drop 後不可再讀）。
/// 【執行緒】持有可重用的讀取緩衝區，所以讀取要 &mut；與所屬查詢同一條執行緒使用。
pub struct PdhCounter {
    handle: PDH_HCOUNTER,
    // 以 u64 為單位保證 8 位元組對齊（PDH_FMT_COUNTERVALUE_ITEM_W 含指標）
    buffer: Vec<u64>,
}

unsafe impl Send for PdhCounter {}

impl PdhCounter {
    /// 【何時能呼叫】所屬 PdhQuery 至少 collect 過一次之後。
    /// 【行為】讀萬用字元計數器展開後的每個執行個體，回傳（執行個體名稱, 值）清單；
    ///   狀態無效的執行個體（例如速率計數器的第一筆）不列入。讀取失敗回傳空清單。
    ///   no_cap_100 為 true 時百分比不截在 100。
    pub fn read_array(&mut self, no_cap_100: bool) -> Vec<(String, f64)> {
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | if no_cap_100 { PDH_FMT_NOCAP100 } else { 0 });
        let mut size = (self.buffer.len() * 8) as u32;
        let mut count = 0u32;
        let item_ptr = |b: &mut Vec<u64>| if b.is_empty() { None } else { Some(b.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W) };
        let mut rc = unsafe { PdhGetFormattedCounterArrayW(self.handle, format, &mut size, &mut count, item_ptr(&mut self.buffer)) };
        if rc == PDH_MORE_DATA {
            // 執行個體數會變動（GPU Engine 以行程為單位），多留一些空間減少重配
            let bytes = size as usize + size as usize / 2 + 1024;
            self.buffer = vec![0u64; bytes / 8 + 1];
            size = (self.buffer.len() * 8) as u32;
            rc = unsafe { PdhGetFormattedCounterArrayW(self.handle, format, &mut size, &mut count, item_ptr(&mut self.buffer)) };
        }
        let mut result = Vec::new();
        if rc != 0 || self.buffer.is_empty() {
            return result;
        }
        let items = self.buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..count as usize {
            let item = unsafe { &*items.add(i) };
            let status = item.FmtValue.CStatus;
            if status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let name = unsafe { item.szName.to_string() }.unwrap_or_default();
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            result.push((name, value));
        }
        result
    }

    /// 【何時能呼叫】所屬 PdhQuery 至少 collect 過一次之後（速率計數器要兩次）。
    /// 【行為】讀單一（非萬用字元）計數器的值；狀態無效或讀取失敗回傳 None。
    pub fn read_single(&self, no_cap_100: bool) -> Option<f64> {
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | if no_cap_100 { PDH_FMT_NOCAP100 } else { 0 });
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let rc = unsafe { PdhGetFormattedCounterValue(self.handle, format, None, &mut value) };
        if rc != 0 || (value.CStatus != PDH_CSTATUS_VALID_DATA && value.CStatus != PDH_CSTATUS_NEW_DATA) {
            return None;
        }
        Some(unsafe { value.Anonymous.doubleValue })
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 這台是中文語系 Windows，一律 PdhAddEnglishCounterW；用在地化路徑會加不進去。
// 2026-12-10 PDH_FMT_COUNTERVALUE_ITEM_W 在 x64 是 24 位元組（指標 8 + CStatus 4 + 補齊 4 + 值 8）；
//   這裡直接用 windows crate 的結構讀，不手算位移；緩衝區用 Vec<u64> 確保 8 位元組對齊。
// 2026-12-10 PDH_FMT_NOCAP100 在 windows 0.62 沒有具名常數，自己定義為 0x8000；少了它 % Processor Utility 會被截在 100。
// 2026-12-10 PDH 萬用字元計數器（GPU Engine 以 PID 為執行個體）在查詢建立後才啟動的行程，下一次 collect 就會出現，不必重建查詢（C# 版已驗證）。
// #endregion
