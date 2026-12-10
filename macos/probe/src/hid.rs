//! IOHID 溫度感測器：Apple 晶片把一部分溫度感測器掛在 HID 事件系統上，每個感測器有個產品名（例如 "PMU tdie1"）。

use core_foundation::base::TCFType;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::string::CFStringRef;

use crate::ffi::*;

const EVENT_TEMPERATURE: i64 = 15;

/// 【行為】讀所有 HID 溫度感測器，回傳（產品名, 攝氏度）；讀不到值的感測器不列。不需要任何權限。
pub fn temperatures() -> Vec<(String, f64)> {
    let mut out = Vec::new();
    unsafe {
        let client = IOHIDEventSystemClientCreate(std::ptr::null());
        if client.is_null() {
            return out;
        }
        let matching = CFDictionary::from_CFType_pairs(&[
            (CFString::new("PrimaryUsagePage"), CFNumber::from(0xff00i32)),
            (CFString::new("PrimaryUsage"), CFNumber::from(5i32)),
        ]);
        IOHIDEventSystemClientSetMatching(client, matching.as_concrete_TypeRef());
        let services = IOHIDEventSystemClientCopyServices(client);
        let product = CFString::new("Product");
        array_for_each(services, |svc| {
            let name = IOHIDServiceClientCopyProperty(svc, product.as_concrete_TypeRef());
            let event = IOHIDServiceClientCopyEvent(svc, EVENT_TEMPERATURE, 0, 0);
            if !event.is_null() {
                let t = IOHIDEventGetFloatValue(event, (EVENT_TEMPERATURE << 16) as i32);
                out.push((cf_to_string(name as CFStringRef), t));
                CFRelease(event as CFTypeRef);
            }
            if !name.is_null() {
                CFRelease(name);
            }
        });
        if !services.is_null() {
            CFRelease(services as CFTypeRef);
        }
        CFRelease(client as CFTypeRef);
    }
    out
}
