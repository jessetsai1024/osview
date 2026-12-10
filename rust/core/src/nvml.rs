//! NVIDIA GPU 溫度：執行期載入 nvml.dll（隨 NVIDIA 驅動裝在 System32），不需要管理員權限。
//! 對應 C# 版借 LibreHardwareMonitor 的 NvAPI 讀 GPU 溫度的那一段。

use std::collections::HashMap;
use std::ffi::c_void;

use windows::core::{s, w};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type InitFn = unsafe extern "C" fn() -> i32;
type ShutdownFn = unsafe extern "C" fn() -> i32;
type CountFn = unsafe extern "C" fn(*mut u32) -> i32;
type HandleFn = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type NameFn = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32;
type TempFn = unsafe extern "C" fn(*mut c_void, i32, *mut u32) -> i32;

/// NVML_TEMPERATURE_GPU：GPU 核心溫度感測器。
const NVML_TEMPERATURE_GPU: i32 = 0;

/// 【職責】已初始化的 NVML；列出每張 NVIDIA GPU 的名稱並可讀其核心溫度。
/// 【生命週期】init 成功後持有 nvml.dll 與各裝置控制代碼；drop 時呼叫 nvmlShutdown 並卸載。
/// 【執行緒】標成 Send，供溫度執行緒持有；NVML 本身可多執行緒呼叫，但這裡只由溫度執行緒用。
pub struct Nvml {
    lib: HMODULE,
    shutdown: ShutdownFn,
    get_temp: TempFn,
    /// （裝置名稱, 裝置控制代碼）。
    devices: Vec<(String, *mut c_void)>,
}

unsafe impl Send for Nvml {}

impl Nvml {
    /// 【何時能呼叫】任何時候，不需要管理員。
    /// 【行為】載入 nvml.dll、nvmlInit_v2、列舉裝置並讀名稱。
    /// 【會失敗】沒有 nvml.dll（沒裝 NVIDIA 驅動）、缺函式或初始化失敗時回傳 Err（說明文字）。
    pub fn init() -> Result<Nvml, String> {
        unsafe {
            let lib = LoadLibraryW(w!("nvml.dll")).map_err(|e| format!("載入 nvml.dll 失敗：0x{:08X}", e.code().0 as u32))?;
            let result = (|| {
                let init: InitFn = std::mem::transmute(GetProcAddress(lib, s!("nvmlInit_v2")).ok_or("缺 nvmlInit_v2")?);
                let shutdown: ShutdownFn = std::mem::transmute(GetProcAddress(lib, s!("nvmlShutdown")).ok_or("缺 nvmlShutdown")?);
                let count: CountFn = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetCount_v2")).ok_or("缺 nvmlDeviceGetCount_v2")?);
                let by_index: HandleFn = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetHandleByIndex_v2")).ok_or("缺 nvmlDeviceGetHandleByIndex_v2")?);
                let name: NameFn = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetName")).ok_or("缺 nvmlDeviceGetName")?);
                let get_temp: TempFn = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetTemperature")).ok_or("缺 nvmlDeviceGetTemperature")?);
                let rc = init();
                if rc != 0 {
                    return Err(format!("nvmlInit_v2 失敗：{rc}"));
                }
                let mut n = 0u32;
                let mut devices = Vec::new();
                if count(&mut n) == 0 {
                    for i in 0..n {
                        let mut dev: *mut c_void = std::ptr::null_mut();
                        if by_index(i, &mut dev) != 0 {
                            continue;
                        }
                        let mut buf = [0u8; 96];
                        if name(dev, buf.as_mut_ptr(), buf.len() as u32) != 0 {
                            continue;
                        }
                        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                        devices.push((String::from_utf8_lossy(&buf[..end]).trim().to_string(), dev));
                    }
                }
                Ok(Nvml { lib, shutdown, get_temp, devices })
            })();
            if result.is_err() {
                let _ = FreeLibrary(lib);
            }
            result
        }
    }

    /// 【行為】讀每張 GPU 的核心溫度（°C），鍵是 NVML 回報的裝置名稱轉小寫（方便與 DXGI 名稱不分大小寫比對）；
    ///   讀不到或讀值為 0 的裝置不列入。
    pub fn temperatures(&self) -> HashMap<String, f32> {
        let mut map = HashMap::new();
        for (name, dev) in &self.devices {
            let mut t = 0u32;
            if unsafe { (self.get_temp)(*dev, NVML_TEMPERATURE_GPU, &mut t) } == 0 && t > 0 {
                map.insert(name.to_lowercase(), t as f32);
            }
        }
        map
    }

    /// 偵測到的裝置名稱清單（探測輸出用）。
    pub fn device_names(&self) -> Vec<String> {
        self.devices.iter().map(|(n, _)| n.clone()).collect()
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            let _ = FreeLibrary(self.lib);
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 nvml.dll 在 C:\Windows\System32（隨驅動安裝），LoadLibraryW("nvml.dll") 即可找到；不需管理員。
//   用 nvmlInit_v2 / nvmlDeviceGetCount_v2 / nvmlDeviceGetHandleByIndex_v2 / nvmlDeviceGetName / nvmlDeviceGetTemperature（NVML_TEMPERATURE_GPU = 0）。
// 2026-12-10 與 DXGI 以名稱比對（NVML 名稱「NVIDIA GeForce GTX 1050 Ti」與 DXGI Description 相同）；C# 版比對的是 LHM 硬體名稱，做法等價。
// 2026-12-10 呼叫慣例是 cdecl（extern "C"）；x64 上與 stdcall 無差別，但別改成 32 位元。
// #endregion
