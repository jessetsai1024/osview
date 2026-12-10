//! IOKit、IOReport、SystemConfiguration、Mach 的原始函式宣告，加上 Core Foundation 與 IORegistry 的小工具。
//! 全部是 C 介面；擁有權規則寫在每個工具的契約裡，呼叫端照著做就不會漏放或重放。

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code)]

use std::ffi::{c_char, c_void, CStr, CString};

use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation_sys::base::{CFAllocatorRef, CFGetTypeID, CFRelease, CFTypeRef};
use core_foundation_sys::data::{CFDataGetBytePtr, CFDataGetLength, CFDataGetTypeID, CFDataRef};
use core_foundation_sys::dictionary::{
    CFDictionaryGetCount, CFDictionaryGetKeysAndValues, CFDictionaryGetTypeID, CFDictionaryGetValue, CFDictionaryRef,
    CFMutableDictionaryRef,
};
use core_foundation_sys::number::{
    kCFNumberFloat64Type, kCFNumberSInt64Type, CFBooleanGetTypeID, CFBooleanGetValue, CFBooleanRef, CFNumberGetTypeID,
    CFNumberGetValue, CFNumberRef,
};
use core_foundation_sys::string::{CFStringGetTypeID, CFStringRef};

/// IOKit 物件代號（service、iterator、connection 都是這個型別）。
pub(crate) type io_object_t = u32;
/// IOKit 與 Mach 呼叫的回傳碼；0 是成功。
pub(crate) type kern_return_t = i32;

/// IORegistry 走訪選項：往下（或往上）一路遞迴。
pub(crate) const kIORegistryIterateRecursively: u32 = 1;
/// IORegistry 走訪選項：往父節點方向找。
pub(crate) const kIORegistryIterateParents: u32 = 2;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    /// 依類別名建 matching 字典；交給 IOServiceGetMatchingService(s) 後擁有權轉給 IOKit。
    pub(crate) fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    /// 依 BSD 名稱（例如 disk0）建 matching 字典；擁有權規則同 IOServiceMatching。
    pub(crate) fn IOBSDNameMatching(main_port: u32, options: u32, bsd_name: *const c_char) -> CFMutableDictionaryRef;
    /// 找所有符合的 service，回傳 iterator（呼叫端 IOObjectRelease）；會吃掉 matching。
    pub(crate) fn IOServiceGetMatchingServices(main_port: u32, matching: CFDictionaryRef, it: *mut io_object_t) -> kern_return_t;
    /// 找第一個符合的 service（呼叫端 IOObjectRelease，0 表示沒有）；會吃掉 matching。
    pub(crate) fn IOServiceGetMatchingService(main_port: u32, matching: CFDictionaryRef) -> io_object_t;
    /// iterator 的下一個物件（呼叫端 IOObjectRelease）；0 表示走完。
    pub(crate) fn IOIteratorNext(it: io_object_t) -> io_object_t;
    /// 放掉一個 IOKit 物件參考。
    pub(crate) fn IOObjectRelease(o: io_object_t) -> kern_return_t;
    /// 多持有一個 IOKit 物件參考。
    pub(crate) fn IOObjectRetain(o: io_object_t) -> kern_return_t;
    /// 物件是不是某類別（含子類別）；非 0 表示是。
    pub(crate) fn IOObjectConformsTo(o: io_object_t, class: *const c_char) -> u32;
    /// 節點名稱寫進 128 位元組的緩衝區。
    pub(crate) fn IORegistryEntryGetName(e: io_object_t, name: *mut c_char) -> kern_return_t;
    /// 節點的唯一編號。
    pub(crate) fn IORegistryEntryGetRegistryEntryID(e: io_object_t, id: *mut u64) -> kern_return_t;
    /// 依路徑取節點（呼叫端 IOObjectRelease）；0 表示找不到。
    pub(crate) fn IORegistryEntryFromPath(main_port: u32, path: *const c_char) -> io_object_t;
    /// 某平面上的父節點（呼叫端 IOObjectRelease）。
    pub(crate) fn IORegistryEntryGetParentEntry(e: io_object_t, plane: *const c_char, parent: *mut io_object_t) -> kern_return_t;
    /// 某平面上子節點的 iterator（呼叫端 IOObjectRelease）。
    pub(crate) fn IORegistryEntryGetChildIterator(e: io_object_t, plane: *const c_char, it: *mut io_object_t) -> kern_return_t;
    /// 拷貝全部屬性成新字典（呼叫端 CFRelease）；很貴。
    pub(crate) fn IORegistryEntryCreateCFProperties(
        e: io_object_t,
        props: *mut CFMutableDictionaryRef,
        alloc: CFAllocatorRef,
        options: u32,
    ) -> kern_return_t;
    /// 拷貝單一屬性（呼叫端 CFRelease）；null 表示沒有。
    pub(crate) fn IORegistryEntryCreateCFProperty(e: io_object_t, key: CFStringRef, alloc: CFAllocatorRef, options: u32) -> CFTypeRef;
    /// 沿平面往上或往下找第一個有該屬性的節點並拷貝值（呼叫端 CFRelease）。
    pub(crate) fn IORegistryEntrySearchCFProperty(
        e: io_object_t,
        plane: *const c_char,
        key: CFStringRef,
        alloc: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    /// 開 user client 連線（呼叫端 IOServiceClose）。
    pub(crate) fn IOServiceOpen(svc: io_object_t, task: u32, kind: u32, conn: *mut io_object_t) -> kern_return_t;
    /// 關 user client 連線。
    pub(crate) fn IOServiceClose(conn: io_object_t) -> kern_return_t;
    /// 對 user client 呼叫一個結構進、結構出的方法（SMC 用 selector 2）。
    pub(crate) fn IOConnectCallStructMethod(
        conn: io_object_t,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> kern_return_t;
}

#[link(name = "IOReport", kind = "dylib")]
unsafe extern "C" {
    /// （私有）某群組／子群組的頻道表，新物件（呼叫端 CFRelease）；子群組給 null 表示整組。
    pub(crate) fn IOReportCopyChannelsInGroup(group: CFStringRef, subgroup: CFStringRef, a: u64, b: u64, c: u64) -> CFMutableDictionaryRef;
    /// （私有）把 b 的頻道併進 a；不轉移 b 的擁有權。
    pub(crate) fn IOReportMergeChannels(a: CFMutableDictionaryRef, b: CFDictionaryRef, nil: CFTypeRef);
    /// （私有）依頻道表建訂閱；回傳的訂閱與 subbed 都是新物件。
    pub(crate) fn IOReportCreateSubscription(
        a: *const c_void,
        desired: CFMutableDictionaryRef,
        subbed: *mut CFMutableDictionaryRef,
        channel_id: u64,
        b: CFTypeRef,
    ) -> *const c_void;
    /// （私有）取一份累計值樣本，新物件（呼叫端 CFRelease）。
    pub(crate) fn IOReportCreateSamples(sub: *const c_void, channels: CFMutableDictionaryRef, a: CFTypeRef) -> CFDictionaryRef;
    /// （私有）兩份樣本的差值，新物件（呼叫端 CFRelease）。
    pub(crate) fn IOReportCreateSamplesDelta(prev: CFDictionaryRef, cur: CFDictionaryRef, a: CFTypeRef) -> CFDictionaryRef;
    /// （私有）頻道的群組名，不轉移擁有權。
    pub(crate) fn IOReportChannelGetGroup(ch: CFDictionaryRef) -> CFStringRef;
    /// （私有）頻道的子群組名，不轉移擁有權。
    pub(crate) fn IOReportChannelGetSubGroup(ch: CFDictionaryRef) -> CFStringRef;
    /// （私有）頻道名，不轉移擁有權。
    pub(crate) fn IOReportChannelGetChannelName(ch: CFDictionaryRef) -> CFStringRef;
    /// （私有）單位（例如 nJ），不轉移擁有權。
    pub(crate) fn IOReportChannelGetUnitLabel(ch: CFDictionaryRef) -> CFStringRef;
    /// （私有）頻道格式；只信低 8 位元，1 是單值、2 是狀態。
    pub(crate) fn IOReportChannelGetFormat(ch: CFDictionaryRef) -> u32;
    /// （私有）單值頻道的整數值。
    pub(crate) fn IOReportSimpleGetIntegerValue(ch: CFDictionaryRef, a: i32) -> i64;
    /// （私有）狀態型頻道的狀態數。
    pub(crate) fn IOReportStateGetCount(ch: CFDictionaryRef) -> i32;
    /// （私有）第 i 個狀態的名稱，不轉移擁有權。
    pub(crate) fn IOReportStateGetNameForIndex(ch: CFDictionaryRef, i: i32) -> CFStringRef;
    /// （私有）第 i 個狀態的停留時間。
    pub(crate) fn IOReportStateGetResidency(ch: CFDictionaryRef, i: i32) -> i64;
}

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    /// Wi-Fi 介面的種類字串。
    pub(crate) static kSCNetworkInterfaceTypeIEEE80211: CFStringRef;
    /// 乙太網路介面的種類字串。
    pub(crate) static kSCNetworkInterfaceTypeEthernet: CFStringRef;
    /// 所有網路介面的陣列，新物件（呼叫端 CFRelease）。
    pub(crate) fn SCNetworkInterfaceCopyAll() -> CFArrayRef;
    /// 介面的 BSD 名稱，不轉移擁有權。
    pub(crate) fn SCNetworkInterfaceGetBSDName(iface: CFTypeRef) -> CFStringRef;
    /// 介面的顯示名稱（依本行程語系），不轉移擁有權。
    pub(crate) fn SCNetworkInterfaceGetLocalizedDisplayName(iface: CFTypeRef) -> CFStringRef;
    /// 介面種類字串，不轉移擁有權。
    pub(crate) fn SCNetworkInterfaceGetInterfaceType(iface: CFTypeRef) -> CFStringRef;
    /// 介面的硬體位址字串，不轉移擁有權。
    pub(crate) fn SCNetworkInterfaceGetHardwareAddressString(iface: CFTypeRef) -> CFStringRef;
}

unsafe extern "C" {
    static mach_task_self_: u32;
    /// 預設處理器集的名稱 port（不需權限）。
    pub(crate) fn processor_set_default(host: u32, pset: *mut u32) -> kern_return_t;
    /// 處理器集的統計（flavor 用 PROCESSOR_SET_LOAD_INFO 取行程數與執行緒數）。
    pub(crate) fn processor_set_statistics(pset: u32, flavor: i32, info: *mut i32, count: *mut u32) -> kern_return_t;
}

/// 【行為】目前行程的 Mach task 代號（C 的 mach_task_self() 巨集讀的就是這個全域變數）。
pub(crate) fn task_self() -> u32 {
    unsafe { mach_task_self_ }
}

/// 【行為】CFString（不轉移擁有權）轉成 Rust 字串；null 回空字串。
pub(crate) fn cf_to_string(s: CFStringRef) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { CFString::wrap_under_get_rule(s) }.to_string()
}

/// 【行為】在 CFDictionary 裡用字串鍵查值；字典是 null 或查不到回 null。回傳值不轉移擁有權。
pub(crate) fn dict_get(d: CFDictionaryRef, key: &str) -> CFTypeRef {
    if d.is_null() {
        return std::ptr::null();
    }
    let k = CFString::new(key);
    unsafe { CFDictionaryGetValue(d, k.as_concrete_TypeRef() as *const c_void) }
}

/// 【行為】用一個已建好的 CFString 鍵查值（給每次取樣都查同一組鍵的地方，省掉每次建字串）；查不到回 null，不轉移擁有權。
pub(crate) fn dict_get_cf(d: CFDictionaryRef, key: &CFString) -> CFTypeRef {
    if d.is_null() {
        return std::ptr::null();
    }
    unsafe { CFDictionaryGetValue(d, key.as_concrete_TypeRef() as *const c_void) }
}

/// 【行為】把 CFArray 的每個元素（不轉移擁有權）交給 f。null 陣列什麼都不做。
pub(crate) fn array_for_each(a: CFArrayRef, mut f: impl FnMut(CFTypeRef)) {
    if a.is_null() {
        return;
    }
    let n = unsafe { CFArrayGetCount(a) };
    for i in 0..n {
        f(unsafe { CFArrayGetValueAtIndex(a, i) });
    }
}

/// 【行為】走訪 CFDictionary 的所有鍵值對；鍵若不是字串就跳過。null 字典什麼都不做。
pub(crate) fn dict_for_each(d: CFDictionaryRef, mut f: impl FnMut(String, CFTypeRef)) {
    if d.is_null() {
        return;
    }
    let n = unsafe { CFDictionaryGetCount(d) } as usize;
    let mut keys = vec![std::ptr::null(); n];
    let mut vals = vec![std::ptr::null(); n];
    unsafe { CFDictionaryGetKeysAndValues(d, keys.as_mut_ptr(), vals.as_mut_ptr()) };
    for (k, v) in keys.into_iter().zip(vals) {
        if unsafe { CFGetTypeID(k) == CFStringGetTypeID() } {
            f(cf_to_string(k as CFStringRef), v);
        }
    }
}

/// 【行為】CFData 的內容複製成 Vec；不是 CFData 時回 None。
pub(crate) fn cf_data(v: CFTypeRef) -> Option<Vec<u8>> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFDataGetTypeID() } {
        return None;
    }
    let d = v as CFDataRef;
    let len = unsafe { CFDataGetLength(d) } as usize;
    let p = unsafe { CFDataGetBytePtr(d) };
    Some(unsafe { std::slice::from_raw_parts(p, len) }.to_vec())
}

/// 【行為】CFNumber 轉 i64（浮點數會被截斷）；不是 CFNumber 時回 None。
pub(crate) fn cf_i64(v: CFTypeRef) -> Option<i64> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFNumberGetTypeID() } {
        return None;
    }
    let mut out = 0i64;
    let ok = unsafe { CFNumberGetValue(v as CFNumberRef, kCFNumberSInt64Type, &mut out as *mut i64 as *mut c_void) };
    ok.then_some(out)
}

/// 【行為】CFNumber 轉 f64；不是 CFNumber 時回 None。
pub(crate) fn cf_f64(v: CFTypeRef) -> Option<f64> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFNumberGetTypeID() } {
        return None;
    }
    let mut out = 0f64;
    let ok = unsafe { CFNumberGetValue(v as CFNumberRef, kCFNumberFloat64Type, &mut out as *mut f64 as *mut c_void) };
    ok.then_some(out)
}

/// 【行為】CFBoolean 轉 bool；不是 CFBoolean 時回 None。
pub(crate) fn cf_bool(v: CFTypeRef) -> Option<bool> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFBooleanGetTypeID() } {
        return None;
    }
    Some(unsafe { CFBooleanGetValue(v as CFBooleanRef) })
}

/// 【行為】CFString 轉 Rust 字串；不是 CFString 時回 None。
pub(crate) fn cf_string(v: CFTypeRef) -> Option<String> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFStringGetTypeID() } {
        return None;
    }
    Some(cf_to_string(v as CFStringRef))
}

/// 【行為】判斷是不是 CFDictionary（null 回 false）。
pub(crate) fn is_dict(v: CFTypeRef) -> bool {
    !v.is_null() && unsafe { CFGetTypeID(v) == CFDictionaryGetTypeID() }
}

/// 【職責】持有一個「Create／Copy 規則」拿到的 CF 物件，離開範圍時 CFRelease；null 也可以放，Drop 時略過。
pub(crate) struct CfOwned(pub(crate) CFTypeRef);

impl CfOwned {
    /// 原始指標（不轉移擁有權）；可能是 null。
    pub(crate) fn get(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfOwned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

/// 【職責】持有一個 IOKit 物件代號，離開範圍時 IOObjectRelease；0 也可以放，Drop 時略過。
/// 【執行緒】IOKit 物件代號是行程內的 Mach port 名稱，可以跨執行緒傳遞。
pub(crate) struct IoObject(pub(crate) io_object_t);

impl IoObject {
    /// 原始代號（不轉移擁有權）。
    pub(crate) fn raw(&self) -> io_object_t {
        self.0
    }

    /// 【行為】讀這個物件的單一屬性（只問這一個鍵，不拷貝全部屬性）；讀不到回 null 內容的 CfOwned。
    pub(crate) fn property(&self, key: &CFString) -> CfOwned {
        CfOwned(unsafe { IORegistryEntryCreateCFProperty(self.0, key.as_concrete_TypeRef(), std::ptr::null(), 0) })
    }

    /// 【行為】從這個物件往父節點方向（含自己）在 IOService 平面找第一個有 key 屬性的，回傳它的值；找不到回 null 內容。
    pub(crate) fn search_parents(&self, key: &str) -> CfOwned {
        let k = CFString::new(key);
        let plane = c"IOService";
        CfOwned(unsafe {
            IORegistryEntrySearchCFProperty(
                self.0,
                plane.as_ptr(),
                k.as_concrete_TypeRef(),
                std::ptr::null(),
                kIORegistryIterateRecursively | kIORegistryIterateParents,
            )
        })
    }

    /// 【行為】IOService 平面上的父節點；沒有時回 None。
    pub(crate) fn parent(&self) -> Option<IoObject> {
        let mut p: io_object_t = 0;
        let kr = unsafe { IORegistryEntryGetParentEntry(self.0, c"IOService".as_ptr(), &mut p) };
        (kr == 0 && p != 0).then_some(IoObject(p))
    }

    /// 【行為】plane 平面（例如 c"IOService"、c"IODeviceTree"）上的直接子節點（每個都已 retain，交給呼叫端）。
    pub(crate) fn children(&self, plane: &CStr) -> Vec<IoObject> {
        let mut it: io_object_t = 0;
        let mut out = Vec::new();
        if unsafe { IORegistryEntryGetChildIterator(self.0, plane.as_ptr(), &mut it) } != 0 {
            return out;
        }
        loop {
            let e = unsafe { IOIteratorNext(it) };
            if e == 0 {
                break;
            }
            out.push(IoObject(e));
        }
        unsafe { IOObjectRelease(it) };
        out
    }

    /// 【行為】是不是 class（或其子類別）的實例。
    pub(crate) fn conforms_to(&self, class: &CStr) -> bool {
        unsafe { IOObjectConformsTo(self.0, class.as_ptr()) != 0 }
    }

    /// IORegistry 裡這個節點的唯一編號（開機期間不變）；讀不到回 0。
    pub(crate) fn registry_id(&self) -> u64 {
        let mut id = 0u64;
        unsafe { IORegistryEntryGetRegistryEntryID(self.0, &mut id) };
        id
    }

    /// 【行為】讀全部屬性交給 f 看；讀不到就不呼叫 f。比 property 貴很多，只給啟動時或每 10 秒一次的地方用。
    pub(crate) fn with_properties(&self, f: impl FnOnce(CFDictionaryRef)) {
        let mut props: CFMutableDictionaryRef = std::ptr::null_mut();
        let kr = unsafe { IORegistryEntryCreateCFProperties(self.0, &mut props, std::ptr::null(), 0) };
        if kr == 0 && !props.is_null() {
            f(props);
            unsafe { CFRelease(props as CFTypeRef) };
        }
    }
}

impl Drop for IoObject {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { IOObjectRelease(self.0) };
        }
    }
}

// SAFETY：io_object_t 是 Mach port 名稱，IOKit 的這些呼叫本身是執行緒安全的；IoObject 不可複製，擁有權唯一。
unsafe impl Send for IoObject {}

/// 【行為】列出 IOKit 裡某個類別（含子類別）的所有 service，每個都已 retain，交給呼叫端。
pub(crate) fn services(class: &str) -> Vec<IoObject> {
    let cname = CString::new(class).unwrap();
    matching_services(unsafe { IOServiceMatching(cname.as_ptr()) })
}

/// 【行為】用一份 matching 字典找 service（字典的擁有權交給 IOKit）；每個都已 retain，交給呼叫端。
pub(crate) fn matching_services(matching: CFMutableDictionaryRef) -> Vec<IoObject> {
    let mut out = Vec::new();
    if matching.is_null() {
        return out;
    }
    let mut it: io_object_t = 0;
    if unsafe { IOServiceGetMatchingServices(0, matching as CFDictionaryRef, &mut it) } != 0 {
        return out;
    }
    loop {
        let e = unsafe { IOIteratorNext(it) };
        if e == 0 {
            break;
        }
        out.push(IoObject(e));
    }
    unsafe { IOObjectRelease(it) };
    out
}

/// 【行為】IORegistry 節點的名稱（例如 "pmgr"、"AppleSMCKeysEndpoint"）。
pub(crate) fn entry_name(e: &IoObject) -> String {
    let mut buf = [0 as c_char; 128];
    unsafe { IORegistryEntryGetName(e.raw(), buf.as_mut_ptr()) };
    unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
}

/// 【行為】用路徑取 IORegistry 節點，例如 "IODeviceTree:/product"；找不到回 None。
pub(crate) fn entry_from_path(path: &str) -> Option<IoObject> {
    let p = CString::new(path).ok()?;
    let e = unsafe { IORegistryEntryFromPath(0, p.as_ptr()) };
    (e != 0).then_some(IoObject(e))
}

/// 【行為】用 BSD 名稱（例如 "disk3s1s1"）找 IOMedia；找不到回 None。
pub(crate) fn media_for_bsd_name(name: &str) -> Option<IoObject> {
    let n = CString::new(name).ok()?;
    let matching = unsafe { IOBSDNameMatching(0, 0, n.as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let e = unsafe { IOServiceGetMatchingService(0, matching as CFDictionaryRef) };
    (e != 0).then_some(IoObject(e))
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 從 probe/src/ffi.rs 複製後擴充。IOReport 與 IOHID 是 Apple 私有函式，簽章照開源工具（macmon、asitop）；
//   SDK 有 libIOReport.tbd 所以能直接連結。IOReportChannelGetFormat 回傳值只信低 8 位元。
// 2026-12-10 IOServiceGetMatchingService(s) 會吃掉 matching 字典的擁有權，呼叫後別再 CFRelease 它。
// 2026-12-10 processor_set_default／processor_set_statistics 不在 libc crate 裡，所以自己宣告；flavor 用 libc::PROCESSOR_SET_LOAD_INFO。
// #endregion
