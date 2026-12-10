//! PawnIO 驅動的執行期載入與 MSR 讀取。對應 C# 版借 LibreHardwareMonitor 讀 CPU 溫度的那一段（LHM 0.9.6 也是走 PawnIO）。
//! PawnIOLib.dll 一律用 LoadLibraryW 在執行期載入，不做連結期匯入：沒裝 PawnIO 時程式照樣能啟動，只是讀不到 CPU 溫度。

use std::ffi::c_void;

use windows::core::{s, w, HSTRING, PCSTR};
use windows::Win32::Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, SetThreadAffinityMask};

/// PawnIO 函式庫的安裝路徑（PawnIO 安裝程式的預設位置）。
const PAWNIO_LIB_PATH: &str = r"C:\Program Files\PawnIO\PawnIOLib.dll";
/// Intel MSR 模組（PawnIO 的 .bin 模組），編譯進執行檔；匯出 ioctl_read_msr。
static INTEL_MSR_MODULE: &[u8] = include_bytes!("pawnio-modules/IntelMSR.bin");

type OpenFn = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type LoadFn = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type ExecuteFn = unsafe extern "system" fn(*mut c_void, PCSTR, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type CloseFn = unsafe extern "system" fn(*mut c_void) -> i32;

/// 【職責】一個已載入 IntelMSR 模組的 PawnIO 執行器；可在指定邏輯處理器上讀 MSR。
/// 【生命週期】open 成功後持有函式庫與執行器控制代碼，drop 時關閉執行器並卸載函式庫。
/// 【執行緒】型別標成 Send 讓它能放進溫度執行緒；讀 MSR 時會暫時改呼叫端執行緒的親和性，
///   所以同一個物件只應由同一條專屬執行緒使用（OSView 裡是溫度執行緒）。
pub struct PawnIo {
    lib: HMODULE,
    handle: *mut c_void,
    execute: ExecuteFn,
    close: CloseFn,
}

unsafe impl Send for PawnIo {}

impl PawnIo {
    /// 【何時能呼叫】任何時候；需要系統管理員身分與已安裝的 PawnIO 驅動才會成功。
    /// 【行為】載入 PawnIOLib.dll、開啟執行器、載入 IntelMSR 模組。
    /// 【會失敗】DLL 不存在、缺函式、沒權限、驅動沒裝、模組載入被拒時回傳 Err（說明文字，含 HRESULT）。
    pub fn open() -> Result<PawnIo, String> {
        unsafe {
            let lib = LoadLibraryW(&HSTRING::from(PAWNIO_LIB_PATH)).map_err(|e| format!("載入 PawnIOLib.dll 失敗：0x{:08X}", e.code().0 as u32))?;
            let result = (|| {
                let open: OpenFn = std::mem::transmute(GetProcAddress(lib, s!("pawnio_open")).ok_or("缺 pawnio_open")?);
                let load: LoadFn = std::mem::transmute(GetProcAddress(lib, s!("pawnio_load")).ok_or("缺 pawnio_load")?);
                let execute: ExecuteFn = std::mem::transmute(GetProcAddress(lib, s!("pawnio_execute")).ok_or("缺 pawnio_execute")?);
                let close: CloseFn = std::mem::transmute(GetProcAddress(lib, s!("pawnio_close")).ok_or("缺 pawnio_close")?);
                let mut handle: *mut c_void = std::ptr::null_mut();
                let hr = open(&mut handle);
                if hr < 0 {
                    return Err(format!("pawnio_open 失敗：0x{:08X}", hr as u32));
                }
                let hr = load(handle, INTEL_MSR_MODULE.as_ptr(), INTEL_MSR_MODULE.len());
                if hr < 0 {
                    close(handle);
                    return Err(format!("pawnio_load 失敗：0x{:08X}", hr as u32));
                }
                Ok(PawnIo { lib, handle, execute, close })
            })();
            if result.is_err() {
                let _ = FreeLibrary(lib);
            }
            result
        }
    }

    /// 【何時能呼叫】open 成功之後。
    /// 【行為】在邏輯處理器 lp（處理器群組 0）上讀 MSR msr：先把目前執行緒釘到該處理器、讀完再還原親和性。
    ///   讀取失敗（不存在的 MSR、無法釘住處理器、驅動拒絕）回傳 None。
    pub fn read_msr_on(&self, lp: u32, msr: u32) -> Option<u64> {
        if lp >= 64 {
            return None;
        }
        unsafe {
            let thread = GetCurrentThread();
            let previous = SetThreadAffinityMask(thread, 1usize << lp);
            if previous == 0 {
                return None;
            }
            let input = [msr as u64];
            let mut out = [0u64; 1];
            let mut returned = 0usize;
            let hr = (self.execute)(self.handle, s!("ioctl_read_msr"), input.as_ptr(), 1, out.as_mut_ptr(), 1, &mut returned);
            SetThreadAffinityMask(thread, previous);
            (hr >= 0 && returned >= 1).then_some(out[0])
        }
    }
}

impl Drop for PawnIo {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle);
            let _ = FreeLibrary(self.lib);
        }
    }
}

/// 【行為】目前行程是否以提權（系統管理員）身分執行：看權杖的 TokenElevation；任何一步失敗視為沒提權。
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// 【行為】PawnIO 驅動的裝置打不打得開（\\?\GLOBALROOT\Device\PawnIO）；打不開代表驅動沒裝或沒載入。不載入任何模組，很快。
pub fn device_openable() -> bool {
    unsafe {
        match CreateFileW(
            w!(r"\\?\GLOBALROOT\Device\PawnIO"),
            0xC000_0000, // GENERIC_READ | GENERIC_WRITE
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 MSR 位元定義已對照 LibreHardwareMonitor IntelCpu.cs（master）與 Intel SDM：
//   IA32_THERM_STATUS 0x19C：bit 31 = 讀值有效、bits 22:16 = 數位讀值（低於 TjMax 的度數）；
//   MSR_TEMPERATURE_TARGET 0x1A2：bits 23:16 = TjMax（讀不到時 LHM 退回 100）；
//   IA32_PACKAGE_THERM_STATUS 0x1B1：同 0x19C 的 31 與 22:16，在第一顆核心的第一個邏輯處理器上讀。
//   溫度 = TjMax − 讀值。C# 版探測（管理員）：44 °C 的核心「Distance to TjMax」= 61，所以 TjMax = 105。
// 2026-12-10 MSR 是每個邏輯處理器各自一份，所以讀之前要 SetThreadAffinityMask 釘住，讀完還原（LHM 用 ThreadAffinity.Set 同樣做法）。
// 2026-12-10 PawnIOLib.dll 一律 LoadLibraryW 執行期載入、不做連結期匯入；沒裝 PawnIO 時 exe 仍可啟動。函式簽章取自 C:\Program Files\PawnIO\PawnIOLib.h。
// 2026-12-10 is_elevated 看權杖的 TokenElevation（C# 版用 WindowsPrincipal.IsInRole(Administrator)，在 UAC 下兩者對「沒提權的系統管理員帳號」都回 false）。
// #endregion
