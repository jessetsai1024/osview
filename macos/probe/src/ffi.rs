//! IOKit、IOReport、IOHID 的原始函式宣告與 Core Foundation 小工具。全部是 C 介面，呼叫端自己負責 unsafe。

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_void, CStr};

use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation_sys::base::{CFAllocatorRef, CFGetTypeID, CFRelease, CFTypeRef};
use core_foundation_sys::data::{CFDataGetBytePtr, CFDataGetLength, CFDataGetTypeID, CFDataRef};
use core_foundation_sys::dictionary::{
    CFDictionaryGetCount, CFDictionaryGetKeysAndValues, CFDictionaryGetValue, CFDictionaryRef,
    CFMutableDictionaryRef,
};
use core_foundation_sys::number::{kCFNumberSInt64Type, CFNumberGetTypeID, CFNumberGetValue, CFNumberRef};
use core_foundation_sys::string::{CFStringGetTypeID, CFStringRef};

/// IOKit 物件代號（service、iterator、connection 都是這個型別）。
pub type io_object_t = u32;
/// IOKit 與 Mach 呼叫的回傳碼；0 是成功。
pub type kern_return_t = i32;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    pub fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    pub fn IOServiceGetMatchingServices(main_port: u32, matching: CFDictionaryRef, it: *mut io_object_t) -> kern_return_t;
    pub fn IOIteratorNext(it: io_object_t) -> io_object_t;
    pub fn IOObjectRelease(o: io_object_t) -> kern_return_t;
    pub fn IORegistryEntryGetName(e: io_object_t, name: *mut c_char) -> kern_return_t;
    pub fn IORegistryEntryCreateCFProperties(
        e: io_object_t,
        props: *mut CFMutableDictionaryRef,
        alloc: CFAllocatorRef,
        options: u32,
    ) -> kern_return_t;
    pub fn IOServiceOpen(svc: io_object_t, task: u32, kind: u32, conn: *mut io_object_t) -> kern_return_t;
    pub fn IOServiceClose(conn: io_object_t) -> kern_return_t;
    pub fn IOConnectCallStructMethod(
        conn: io_object_t,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> kern_return_t;

    pub fn IOHIDEventSystemClientCreate(alloc: CFAllocatorRef) -> *const c_void;
    pub fn IOHIDEventSystemClientSetMatching(client: *const c_void, matching: CFDictionaryRef) -> i32;
    pub fn IOHIDEventSystemClientCopyServices(client: *const c_void) -> CFArrayRef;
    pub fn IOHIDServiceClientCopyProperty(svc: *const c_void, key: CFStringRef) -> CFTypeRef;
    pub fn IOHIDServiceClientCopyEvent(svc: *const c_void, kind: i64, a: i32, b: i64) -> *const c_void;
    pub fn IOHIDEventGetFloatValue(event: *const c_void, field: i32) -> f64;
}

#[link(name = "IOReport", kind = "dylib")]
unsafe extern "C" {
    pub fn IOReportCopyAllChannels(a: u64, b: u64) -> CFDictionaryRef;
    pub fn IOReportCopyChannelsInGroup(group: CFStringRef, subgroup: CFStringRef, a: u64, b: u64, c: u64) -> CFMutableDictionaryRef;
    pub fn IOReportMergeChannels(a: CFMutableDictionaryRef, b: CFDictionaryRef, nil: CFTypeRef);
    pub fn IOReportCreateSubscription(
        a: *const c_void,
        desired: CFMutableDictionaryRef,
        subbed: *mut CFMutableDictionaryRef,
        channel_id: u64,
        b: CFTypeRef,
    ) -> *const c_void;
    pub fn IOReportCreateSamples(sub: *const c_void, channels: CFMutableDictionaryRef, a: CFTypeRef) -> CFDictionaryRef;
    pub fn IOReportCreateSamplesDelta(prev: CFDictionaryRef, cur: CFDictionaryRef, a: CFTypeRef) -> CFDictionaryRef;
    pub fn IOReportChannelGetGroup(ch: CFDictionaryRef) -> CFStringRef;
    pub fn IOReportChannelGetSubGroup(ch: CFDictionaryRef) -> CFStringRef;
    pub fn IOReportChannelGetChannelName(ch: CFDictionaryRef) -> CFStringRef;
    pub fn IOReportChannelGetUnitLabel(ch: CFDictionaryRef) -> CFStringRef;
    pub fn IOReportChannelGetFormat(ch: CFDictionaryRef) -> u32;
    pub fn IOReportSimpleGetIntegerValue(ch: CFDictionaryRef, a: i32) -> i64;
    pub fn IOReportStateGetCount(ch: CFDictionaryRef) -> i32;
    pub fn IOReportStateGetNameForIndex(ch: CFDictionaryRef, i: i32) -> CFStringRef;
    pub fn IOReportStateGetResidency(ch: CFDictionaryRef, i: i32) -> i64;
}

unsafe extern "C" {
    static mach_task_self_: u32;
}

/// 【行為】目前行程的 Mach task 代號（C 的 mach_task_self() 巨集讀的就是這個全域變數）。
pub fn task_self() -> u32 {
    unsafe { mach_task_self_ }
}

/// 【行為】CFString（不轉移擁有權）轉成 Rust 字串；null 回空字串。
pub fn cf_to_string(s: CFStringRef) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { CFString::wrap_under_get_rule(s) }.to_string()
}

/// 【行為】在 CFDictionary 裡用字串鍵查值；查不到回 null。回傳值不轉移擁有權。
pub fn dict_get(d: CFDictionaryRef, key: &str) -> CFTypeRef {
    let k = CFString::new(key);
    unsafe { CFDictionaryGetValue(d, k.as_concrete_TypeRef() as *const c_void) }
}

/// 【行為】把 CFArray 的每個元素（不轉移擁有權）交給 f。null 陣列什麼都不做。
pub fn array_for_each(a: CFArrayRef, mut f: impl FnMut(CFTypeRef)) {
    if a.is_null() {
        return;
    }
    let n = unsafe { CFArrayGetCount(a) };
    for i in 0..n {
        f(unsafe { CFArrayGetValueAtIndex(a, i) });
    }
}

/// 【行為】走訪 CFDictionary 的所有鍵值對；鍵若不是字串就跳過。
pub fn dict_for_each(d: CFDictionaryRef, mut f: impl FnMut(String, CFTypeRef)) {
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
pub fn cf_data(v: CFTypeRef) -> Option<Vec<u8>> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFDataGetTypeID() } {
        return None;
    }
    let d = v as CFDataRef;
    let len = unsafe { CFDataGetLength(d) } as usize;
    let p = unsafe { CFDataGetBytePtr(d) };
    Some(unsafe { std::slice::from_raw_parts(p, len) }.to_vec())
}

/// 【行為】CFNumber 轉 i64；不是 CFNumber 時回 None。
pub fn cf_i64(v: CFTypeRef) -> Option<i64> {
    if v.is_null() || unsafe { CFGetTypeID(v) != CFNumberGetTypeID() } {
        return None;
    }
    let mut out = 0i64;
    let ok = unsafe { CFNumberGetValue(v as CFNumberRef, kCFNumberSInt64Type, &mut out as *mut i64 as *mut c_void) };
    ok.then_some(out)
}

/// 【行為】走訪 IOKit 裡某個類別的所有 service，把（名稱, 代號）交給 f；f 回傳後代號就被釋放，不要留著。
pub fn for_each_service(class: &str, mut f: impl FnMut(&str, io_object_t)) {
    let cname = std::ffi::CString::new(class).unwrap();
    let mut it: io_object_t = 0;
    let kr = unsafe { IOServiceGetMatchingServices(0, IOServiceMatching(cname.as_ptr()), &mut it) };
    if kr != 0 {
        return;
    }
    loop {
        let e = unsafe { IOIteratorNext(it) };
        if e == 0 {
            break;
        }
        let mut buf = [0 as c_char; 128];
        unsafe { IORegistryEntryGetName(e, buf.as_mut_ptr()) };
        let name = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned();
        f(&name, e);
        unsafe { IOObjectRelease(e) };
    }
    unsafe { IOObjectRelease(it) };
}

/// 【行為】讀某個 IOKit 物件的全部屬性，交給 f 看；讀不到就不呼叫 f。
pub fn with_properties(e: io_object_t, f: impl FnOnce(CFDictionaryRef)) {
    let mut props: CFMutableDictionaryRef = std::ptr::null_mut();
    let kr = unsafe { IORegistryEntryCreateCFProperties(e, &mut props, std::ptr::null(), 0) };
    if kr == 0 && !props.is_null() {
        f(props);
        unsafe { CFRelease(props as CFTypeRef) };
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 IOReport 與 IOHIDEventSystemClient 都是 Apple 私有函式，簽章是照開源工具（macmon、asitop、smcFanControl）的寫法，
//   Apple 沒有標頭檔。SDK 裡有 libIOReport.tbd 所以能直接連結。IOReportChannelGetFormat 回傳值只信低 8 位元。
// #endregion
