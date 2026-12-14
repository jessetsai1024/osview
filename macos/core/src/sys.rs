//! 公開系統呼叫的薄包裝：sysctl、Mach 的 CPU tick 與虛擬記憶體統計、處理程序與執行緒數、平均負載、開機時間。
//! 都不需要特殊權限。

use std::ffi::{c_void, CString};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::ffi::{processor_set_default, processor_set_statistics};

/// 【行為】讀字串型 sysctl（例如 "hw.model"）；不存在回 None。尾端的 NUL 會去掉。
pub(crate) fn sysctl_string(name: &str) -> Option<String> {
    let bytes = sysctl_raw(name)?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).trim().to_string())
}

/// 【行為】讀整數型 sysctl（4 或 8 位元組都可以）；不存在或長度不對回 None。
pub(crate) fn sysctl_u64(name: &str) -> Option<u64> {
    let b = sysctl_raw(name)?;
    match b.len() {
        4 => Some(u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as u64),
        8 => Some(u64::from_ne_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])),
        _ => None,
    }
}

/// 【行為】把 sysctl 的原始內容讀成位元組；不存在回 None。
pub(crate) fn sysctl_raw(name: &str) -> Option<Vec<u8>> {
    let c = CString::new(name).ok()?;
    let mut len: usize = 0;
    if unsafe { libc::sysctlbyname(c.as_ptr(), std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    if unsafe { libc::sysctlbyname(c.as_ptr(), buf.as_mut_ptr() as *mut c_void, &mut len, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

/// 行程內共用的 host port；mach_host_self() 每呼叫一次就多一個參考，所以只取一次。
fn host() -> u32 {
    static HOST: OnceLock<u32> = OnceLock::new();
    #[allow(deprecated)]
    *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
}

/// 【行為】每個邏輯處理器開機以來的 CPU tick（user、system、idle、nice），依邏輯處理器編號排列；失敗回空陣列。
pub(crate) fn cpu_ticks() -> Vec<[u64; 4]> {
    let mut count: libc::natural_t = 0;
    let mut info: libc::processor_info_array_t = std::ptr::null_mut();
    let mut info_count: libc::mach_msg_type_number_t = 0;
    let kr = unsafe { libc::host_processor_info(host(), libc::PROCESSOR_CPU_LOAD_INFO, &mut count, &mut info, &mut info_count) };
    if kr != 0 || info.is_null() {
        return Vec::new();
    }
    let n = count as usize;
    let data = unsafe { std::slice::from_raw_parts(info as *const u32, info_count as usize) };
    let out = (0..n)
        .filter_map(|i| {
            let b = i * libc::CPU_STATE_MAX as usize;
            data.get(b..b + 4).map(|s| {
                [
                    s[libc::CPU_STATE_USER as usize] as u64,
                    s[libc::CPU_STATE_SYSTEM as usize] as u64,
                    s[libc::CPU_STATE_IDLE as usize] as u64,
                    s[libc::CPU_STATE_NICE as usize] as u64,
                ]
            })
        })
        .collect();
    // 核心配給我們的陣列要自己還
    #[allow(deprecated)]
    unsafe {
        libc::vm_deallocate(
            libc::mach_task_self(),
            info as libc::vm_address_t,
            info_count as libc::vm_size_t * size_of::<libc::integer_t>() as libc::vm_size_t,
        )
    };
    out
}

/// 虛擬記憶體統計裡用得到的幾項（頁數）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct VmPages {
    /// 空閒頁（free_count；含 speculative，跟 vm_stat 的 Pages free 不同）。
    pub free: u64,
    /// 預讀的檔案頁（speculative）；同時算在 free 與 external 裡。
    pub speculative: u64,
    /// 系統鎖定（wired）的頁。
    pub wired: u64,
    /// 匿名頁（App 記憶體來源）。
    pub internal: u64,
    /// 檔案頁。
    pub external: u64,
    /// 可清除的頁。
    pub purgeable: u64,
    /// 壓縮器佔用的實體頁。
    pub compressor: u64,
    /// 開機以來累計：壓縮的頁數。
    pub compressions: u64,
    /// 累計：解壓縮的頁數。
    pub decompressions: u64,
    /// 累計：從置換空間讀回的頁數。
    pub swapins: u64,
    /// 累計：寫到置換空間的頁數。
    pub swapouts: u64,
}

/// 【行為】讀 host_statistics64(HOST_VM_INFO64)；失敗回 None。
pub(crate) fn vm_pages() -> Option<VmPages> {
    let mut v: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    let kr = unsafe { libc::host_statistics64(host(), libc::HOST_VM_INFO64, &mut v as *mut _ as *mut libc::integer_t, &mut count) };
    if kr != 0 {
        return None;
    }
    Some(VmPages {
        free: v.free_count as u64,
        speculative: v.speculative_count as u64,
        wired: v.wire_count as u64,
        internal: v.internal_page_count as u64,
        external: v.external_page_count as u64,
        purgeable: v.purgeable_count as u64,
        compressor: v.compressor_page_count as u64,
        compressions: v.compressions,
        decompressions: v.decompressions,
        swapins: v.swapins,
        swapouts: v.swapouts,
    })
}

unsafe extern "C" {
    static vm_kernel_page_size: libc::vm_size_t;
}

/// 【行為】核心的頁大小（位元組，vm_kernel_page_size）；Apple 晶片是 16 KB。讀到 0 時回 16384。
pub(crate) fn page_size() -> u64 {
    let size = unsafe { vm_kernel_page_size } as u64;
    if size > 0 { size } else { 16384 }
}

/// 【行為】置換空間（已使用, 總量）位元組，來自 vm.swapusage；讀不到回 (0, 0)。
pub(crate) fn swap_usage() -> (u64, u64) {
    let Some(b) = sysctl_raw("vm.swapusage") else { return (0, 0) };
    if b.len() < size_of::<libc::xsw_usage>() {
        return (0, 0);
    }
    let x: libc::xsw_usage = unsafe { std::ptr::read_unaligned(b.as_ptr() as *const libc::xsw_usage) };
    (x.xsu_used, x.xsu_total)
}

/// 【行為】kern.memorystatus_vm_pressure_level：1 正常、2 警告、4 嚴重；讀不到回 1。
pub(crate) fn pressure_level() -> u32 {
    sysctl_u64("kern.memorystatus_vm_pressure_level").unwrap_or(1) as u32
}

/// 【行為】1、5、15 分鐘平均負載；失敗回全 0。
pub(crate) fn load_avg() -> [f64; 3] {
    let mut a = [0f64; 3];
    let n = unsafe { libc::getloadavg(a.as_mut_ptr(), 3) };
    if n == 3 { a } else { [0.0; 3] }
}

/// 【行為】開機時刻（kern.boottime）；讀不到回 None。
pub(crate) fn boot_time() -> Option<SystemTime> {
    let b = sysctl_raw("kern.boottime")?;
    if b.len() < size_of::<libc::timeval>() {
        return None;
    }
    let tv: libc::timeval = unsafe { std::ptr::read_unaligned(b.as_ptr() as *const libc::timeval) };
    Some(UNIX_EPOCH + Duration::from_secs(tv.tv_sec as u64) + Duration::from_micros(tv.tv_usec as u64))
}

/// 【行為】處理程序數（proc_listallpids 回傳的數量）；失敗回 None。
pub(crate) fn process_count() -> Option<u32> {
    let estimate = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if estimate <= 0 {
        return None;
    }
    let mut pids = vec![0i32; estimate as usize + 64];
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, (pids.len() * size_of::<i32>()) as i32) };
    (n > 0).then_some(n as u32)
}

/// 【行為】整個系統的執行緒數，來自預設處理器集的 PROCESSOR_SET_LOAD_INFO（與 top 的 threads 一致）；失敗回 None。
/// 【設計備註】刻意不用 proc_pidinfo(PROC_PIDTASKINFO) 的 pti_threadnum 加總：非 root 時 root 的行程讀不到（實測約三成 EPERM），
///   加總只有實際的七成左右。
pub(crate) fn thread_count() -> Option<u32> {
    static PSET: OnceLock<u32> = OnceLock::new();
    let pset = *PSET.get_or_init(|| {
        let mut p = 0u32;
        if unsafe { processor_set_default(host(), &mut p) } == 0 { p } else { 0 }
    });
    if pset == 0 {
        return None;
    }
    let mut info: libc::processor_set_load_info = unsafe { std::mem::zeroed() };
    let mut count = (size_of::<libc::processor_set_load_info>() / size_of::<i32>()) as u32;
    let kr = unsafe {
        processor_set_statistics(pset, libc::PROCESSOR_SET_LOAD_INFO, &mut info as *mut _ as *mut i32, &mut count)
    };
    (kr == 0 && info.thread_count > 0).then_some(info.thread_count as u32)
}

/// 【行為】多久沒有人碰鍵盤、滑鼠或觸控板（秒，IORegistry 的 IOHIDSystem「HIDIdleTime」，奈秒換秒）；讀不到時 None。
pub(crate) fn idle_seconds() -> Option<f64> {
    let key = core_foundation::string::CFString::new("HIDIdleTime");
    crate::ffi::services("IOHIDSystem")
        .iter()
        .find_map(|s| crate::ffi::cf_i64(s.property(&key).get()))
        .filter(|ns| *ns >= 0)
        .map(|ns| ns as f64 / 1e9)
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 實測（非 root）：proc_listallpids 1063、proc_pidinfo 成功 741／失敗 322、pti_threadnum 加總 3892；
//   processor_set_statistics 給 5489，top 同時刻 5490。所以執行緒數用處理器集統計。
// 2026-12-10 free_count 含 speculative（實測 free_count−speculative 等於 vm_stat 的 Pages free），而 speculative 也算在
//   external_page_count（快取檔案）裡；所以 engine 的 free 用 free−speculative，避免同一批頁算兩次（差約幾十 MB）。
// 2026-12-10 host_processor_info 回傳的陣列是核心配給本行程的記憶體，一定要 vm_deallocate，否則 30 次/秒會一直漲。
// #endregion
