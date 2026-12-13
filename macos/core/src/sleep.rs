//! 誰在阻止睡眠：IOPMCopyAssertionsByProcess（不需權限，同 `pmset -g assertions` 的「Listed by owning process」）。
//! 只列真的會擋睡眠或擋螢幕關閉的斷言，略過「使用者正在操作」與 powerd 自己的「螢幕亮著時不睡」。

use core_foundation_sys::array::{CFArrayGetTypeID, CFArrayRef};
use core_foundation_sys::base::{CFGetTypeID, CFTypeRef};
use core_foundation_sys::date::{CFAbsoluteTimeGetCurrent, CFDateGetAbsoluteTime, CFDateGetTypeID, CFDateRef};
use core_foundation_sys::dictionary::{CFDictionaryGetCount, CFDictionaryGetKeysAndValues, CFDictionaryRef};

use crate::ffi::*;
use crate::procs::app_name;
use osview_model::SleepBlocker;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMCopyAssertionsByProcess(assertions: *mut CFDictionaryRef) -> i32;
}

/// 斷言類型 → 中文；不在表裡的類型不列。
fn kind_name(ty: &str) -> Option<&'static str> {
    match ty {
        "PreventUserIdleSystemSleep" | "NoIdleSleepAssertion" => Some("阻止系統睡眠"),
        "PreventUserIdleDisplaySleep" | "NoDisplaySleepAssertion" => Some("阻止螢幕關閉"),
        "PreventSystemSleep" => Some("阻止睡眠（含闔蓋）"),
        _ => None,
    }
}

/// 【行為】列出目前生效、會擋睡眠的斷言，擋最久的排前面；讀不到時回空的。
pub(crate) fn read_sleep_blockers() -> Vec<SleepBlocker> {
    let mut map: CFDictionaryRef = std::ptr::null();
    if unsafe { IOPMCopyAssertionsByProcess(&mut map) } != 0 || map.is_null() {
        return Vec::new();
    }
    let _guard = CfOwned(map as CFTypeRef);
    let n = unsafe { CFDictionaryGetCount(map) } as usize;
    let mut keys = vec![std::ptr::null(); n];
    let mut vals = vec![std::ptr::null(); n];
    unsafe { CFDictionaryGetKeysAndValues(map, keys.as_mut_ptr(), vals.as_mut_ptr()) };
    let now = unsafe { CFAbsoluteTimeGetCurrent() };
    let mut out = Vec::new();
    for (k, list) in keys.into_iter().zip(vals) {
        let Some(pid) = cf_i64(k).map(|p| p as i32) else { continue };
        if list.is_null() || unsafe { CFGetTypeID(list) != CFArrayGetTypeID() } {
            continue;
        }
        array_for_each(list as CFArrayRef, |d| {
            if !is_dict(d) {
                return;
            }
            let d = d as CFDictionaryRef;
            let s = |key: &str| cf_string(dict_get(d, key)).unwrap_or_default();
            let Some(kind) = kind_name(&s("AssertType")) else { return };
            if cf_i64(dict_get(d, "AssertLevel")).unwrap_or(255) == 0 {
                return;
            }
            let process = s("Process Name");
            // powerd 螢幕亮著時一定會擋，不是 App 造成的
            if process == "powerd" {
                return;
            }
            let start = dict_get(d, "AssertStartWhen");
            let seconds = (!start.is_null() && unsafe { CFGetTypeID(start) == CFDateGetTypeID() })
                .then(|| (now - unsafe { CFDateGetAbsoluteTime(start as CFDateRef) }).max(0.0));
            let app = app_name(pid);
            out.push(SleepBlocker {
                app: if app.starts_with("pid ") && !process.is_empty() { process } else { app },
                pid,
                kind: kind.to_string(),
                reason: s("AssertName"),
                seconds,
            });
        });
    }
    out.sort_by(|a, b| b.seconds.unwrap_or(0.0).total_cmp(&a.seconds.unwrap_or(0.0)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind_name("PreventUserIdleSystemSleep"), Some("阻止系統睡眠"));
        assert_eq!(kind_name("UserIsActive"), None);
    }

    /// 自己開一個斷言（caffeinate 的做法），應該讀得到，而且是這個行程。
    #[test]
    fn sees_own_assertion() {
        #[link(name = "IOKit", kind = "framework")]
        unsafe extern "C" {
            fn IOPMAssertionCreateWithName(ty: core_foundation_sys::string::CFStringRef, level: u32, name: core_foundation_sys::string::CFStringRef, id: *mut u32) -> i32;
            fn IOPMAssertionRelease(id: u32) -> i32;
        }
        use core_foundation::base::TCFType;
        use core_foundation::string::CFString;
        let (ty, name) = (CFString::new("PreventUserIdleSystemSleep"), CFString::new("osview test"));
        let mut id = 0u32;
        assert_eq!(unsafe { IOPMAssertionCreateWithName(ty.as_concrete_TypeRef(), 255, name.as_concrete_TypeRef(), &mut id) }, 0);
        let me = std::process::id() as i32;
        let found = read_sleep_blockers().into_iter().any(|b| b.pid == me && b.reason == "osview test" && b.kind == "阻止系統睡眠");
        unsafe { IOPMAssertionRelease(id) };
        assert!(found, "讀不到自己開的斷言");
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 MacBook Air M5：IOPMCopyAssertionsByProcess 回傳 {CFNumber pid: [斷言字典]}，字典鍵有 AssertType、AssertName、
//   Process Name、AssertPID、AssertLevel（255）、AssertStartWhen（CFDate）、HumanReadableReason、AssertTimeoutTimeLeft。
//   螢幕亮著時一定有 powerd「Prevent sleep while display is on」（略過）與 WindowServer 的 UserIsActive（不是擋睡眠，略過）。
// #endregion
