//! WMI 的薄包裝：連到命名空間、執行 WQL 查詢、把每個物件的屬性攤成（名稱, 文字）清單，
//! 另外提供 Win32_PnPEntity.GetDeviceProperties 的呼叫（查裝置位置字樣）。對應 C# 版用 System.Management 的部分。
//! 不用現成的 wmi crate：它綁的 windows 版本不保證與工作區的 0.62 一致，而且不支援呼叫 WMI 方法。

use windows::core::{Interface, BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayCreateVector, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayPutElement,
};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VARIANT_0_0, VT_ARRAY, VT_BSTR, VT_EMPTY, VT_NULL};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_NONSYSTEM_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

/// 【職責】目前執行緒的 COM 初始化憑證；建立時初始化成多執行緒套間，drop 時對應地釋放。
/// 【生命週期】持有期間這條執行緒才可使用 WMI；必須在建立它的那條執行緒上 drop。
/// 【設計備註】執行緒已經被別人以其他套間模式初始化（RPC_E_CHANGED_MODE）時照樣可用，只是不負責釋放。
pub struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    /// 【行為】初始化目前執行緒的 COM（MTA）。S_OK 與 S_FALSE 都要在 drop 時配對 CoUninitialize；
    ///   其他結果（例如已用 STA 初始化）不配對。
    pub fn new() -> ComGuard {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        ComGuard { uninit: hr.is_ok() }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// 一個 WMI 物件的屬性（依 WMI 列舉順序，也就是字母順序）；值是文字，沒有值（NULL、空、陣列）的是 None。
/// 數值屬性（含 uint64 這種 WMI 以字串傳的）一律攤成十進位文字，由呼叫端自己 parse。
pub type WmiRow = Vec<(String, Option<String>)>;

/// 【職責】已連線到某個 WMI 命名空間的服務，可以查詢與呼叫方法。
/// 【生命週期】綁在建立它的執行緒的 ComGuard 之內使用；不可跨執行緒搬動。
pub struct WmiServices {
    services: IWbemServices,
}

impl WmiServices {
    /// 【何時能呼叫】目前執行緒持有 ComGuard 時。
    /// 【行為】連到命名空間（例如 root\cimv2）並設好代理安全性。
    /// 【會失敗】連線失敗時回傳 Err，內容是 HRESULT 十六進位字串。
    pub fn connect(namespace: &str) -> Result<WmiServices, String> {
        let fail = |what: &str, e: windows::core::Error| format!("{what}：0x{:08X}", e.code().0 as u32);
        unsafe {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(|e| fail("CoCreateInstance(WbemLocator)", e))?;
            let services = locator
                .ConnectServer(&BSTR::from(namespace), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
                .map_err(|e| fail("ConnectServer", e))?;
            CoSetProxyBlanket(
                &services,
                10, // RPC_C_AUTHN_WINNT
                0,  // RPC_C_AUTHZ_NONE
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(|e| fail("CoSetProxyBlanket", e))?;
            Ok(WmiServices { services })
        }
    }

    /// 【行為】執行 WQL 查詢，回傳每個結果物件的非系統屬性。
    /// 【會失敗】查詢語法或命名空間不支援時回傳 Err（HRESULT 十六進位字串）。
    pub fn query(&self, wql: &str) -> Result<Vec<WmiRow>, String> {
        let flags = WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
        let en = unsafe { self.services.ExecQuery(&BSTR::from("WQL"), &BSTR::from(wql), flags, None) }
            .map_err(|e| format!("ExecQuery：0x{:08X}", e.code().0 as u32))?;
        let mut rows = Vec::new();
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            let hr = unsafe { en.Next(WBEM_INFINITE, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            if let Some(obj) = objs[0].take() {
                rows.push(read_properties(&obj));
            }
        }
        Ok(rows)
    }

    /// 【行為】查某個 PnP 裝置（Win32_PnPEntity，以 DeviceID 指定）的 DEVPKEY_Device_LocationInfo，
    ///   例如「PCI 匯流排 1、裝置 0、功能 0」（作業系統語系的原文）。查不到或任何一步失敗回傳 None。
    /// 【設計備註】只有 root\cimv2 命名空間的服務才有 Win32_PnPEntity。
    pub fn device_location(&self, device_id: &str) -> Option<String> {
        if device_id.is_empty() {
            return None;
        }
        unsafe {
            let mut class: Option<IWbemClassObject> = None;
            self.services.GetObject(&BSTR::from("Win32_PnPEntity"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None).ok()?;
            let class = class?;
            let mut in_sig: Option<IWbemClassObject> = None;
            class.GetMethod(windows::core::w!("GetDeviceProperties"), 0, &mut in_sig, std::ptr::null_mut()).ok()?;
            let in_params = in_sig?.SpawnInstance(0).ok()?;

            // 輸入參數 devicePropertyKeys：只含一個字串的 BSTR 陣列
            let psa = SafeArrayCreateVector(VT_BSTR, 0, 1);
            if psa.is_null() {
                return None;
            }
            let key = BSTR::from("DEVPKEY_Device_LocationInfo");
            let index = 0i32;
            // SafeArrayPutElement 會複製 BSTR，key 之後正常 drop
            let put = SafeArrayPutElement(psa, &index, key.as_ptr() as *const core::ffi::c_void);
            let mut keys = VARIANT::default();
            keys.Anonymous.Anonymous = core::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VARENUM(VT_ARRAY.0 | VT_BSTR.0),
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: windows::Win32::System::Variant::VARIANT_0_0_0 { parray: psa },
            });
            // keys 擁有 psa；之後不論成敗都由 VARIANT 的 drop 釋放
            put.ok()?;
            in_params.Put(windows::core::w!("devicePropertyKeys"), 0, &keys, 0).ok()?;

            let path = format!("Win32_PnPEntity.DeviceID=\"{}\"", device_id.replace('\\', "\\\\").replace('"', "\\\""));
            let mut out: Option<IWbemClassObject> = None;
            self.services
                .ExecMethod(&BSTR::from(path), &BSTR::from("GetDeviceProperties"), WBEM_GENERIC_FLAG_TYPE(0), None, &in_params, Some(&mut out), None)
                .ok()?;
            let out = out?;
            let mut props = VARIANT::default();
            out.Get(windows::core::w!("deviceProperties"), 0, &mut props, None, None).ok()?;
            let parray = props.Anonymous.Anonymous.Anonymous.parray;
            if parray.is_null() {
                return None;
            }
            let lo = SafeArrayGetLBound(parray, 1).ok()?;
            let hi = SafeArrayGetUBound(parray, 1).ok()?;
            for i in lo..=hi {
                let mut unk: Option<windows::core::IUnknown> = None;
                if SafeArrayGetElement(parray, &i, &mut unk as *mut _ as *mut core::ffi::c_void).is_err() {
                    continue;
                }
                let Some(obj) = unk.and_then(|u| u.cast::<IWbemClassObject>().ok()) else { continue };
                let mut data = VARIANT::default();
                if obj.Get(windows::core::w!("Data"), 0, &mut data, None, None).is_ok()
                    && let Some(text) = variant_text(&data)
                        && !text.trim().is_empty() {
                            return Some(text);
                        }
            }
            None
        }
    }
}

/// 列舉一個 WMI 物件的非系統屬性。
fn read_properties(obj: &IWbemClassObject) -> WmiRow {
    let mut row = WmiRow::new();
    unsafe {
        if obj.BeginEnumeration(WBEM_FLAG_NONSYSTEM_ONLY.0).is_err() {
            return row;
        }
        loop {
            let mut name = BSTR::new();
            let mut value = VARIANT::default();
            if obj.Next(0, &mut name, &mut value, std::ptr::null_mut(), std::ptr::null_mut()).is_err() || name.is_empty() {
                break;
            }
            row.push((name.to_string(), variant_text(&value)));
        }
        let _ = obj.EndEnumeration();
    }
    row
}

/// 把 VARIANT 轉成文字：NULL、空、陣列回傳 None；字串與常見數值型別攤成十進位文字，其他型別回傳 None。
fn variant_text(v: &VARIANT) -> Option<String> {
    let vt = v.vt();
    if vt == VT_EMPTY || vt == VT_NULL || (vt.0 & VT_ARRAY.0) != 0 {
        return None;
    }
    let u = unsafe { &v.Anonymous.Anonymous.Anonymous };
    unsafe {
        match vt.0 {
            8 => Some(u.bstrVal.to_string()),                       // VT_BSTR
            2 => Some(u.iVal.to_string()),                          // VT_I2
            3 | 22 => Some(u.lVal.to_string()),                     // VT_I4、VT_INT
            18 => Some((u.iVal as u16).to_string()),                // VT_UI2
            19 | 23 => Some((u.lVal as u32).to_string()),           // VT_UI4、VT_UINT
            16 => Some((u.bVal as i8).to_string()),                 // VT_I1
            17 => Some(u.bVal.to_string()),                         // VT_UI1
            20 => Some(u.llVal.to_string()),                        // VT_I8
            21 => Some((u.llVal as u64).to_string()),               // VT_UI8
            4 => Some(u.fltVal.to_string()),                        // VT_R4
            5 => Some(u.dblVal.to_string()),                        // VT_R8
            11 => Some((u.boolVal.0 != 0).to_string()),             // VT_BOOL
            _ => None,
        }
    }
}

/// 【行為】在 row 裡以名稱（不分大小寫）找屬性的文字值；找不到或沒有值回傳 None。
pub fn get<'a>(row: &'a WmiRow, name: &str) -> Option<&'a str> {
    row.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_deref())
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 WMI 的 uint64/sint64（例如 MSFT_PhysicalDisk.Size）在 VARIANT 裡是 BSTR 字串，所以屬性一律攤成文字再 parse；
//   char16（MSFT_Partition.DriveLetter）是 VT_I2，文字是十進位字元碼（例如 67 = 'C'）。
// 2026-12-10 GetDeviceProperties 是 Win32_PnPEntity 的方法：用 ExecMethod 搭物件路徑
//   Win32_PnPEntity.DeviceID="PCI\\VEN_..."（反斜線要加倍）；輸入是 BSTR 的 SAFEARRAY，輸出 deviceProperties 是 IUnknown 的 SAFEARRAY，
//   每個元素有 Data 屬性。C# 版是先取實體物件再 InvokeMethod，兩者等價。
// 2026-12-10 WMI 呼叫要在 COM 已初始化的執行緒上；呼叫端（static_info::load_details）每次開專用執行緒並持有 ComGuard，避免和 UI 執行緒的 STA 衝突。
// #endregion
