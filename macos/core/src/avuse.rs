//! 麥克風、播放聲音與相機的使用狀況：CoreAudio 的行程物件（macOS 14 起，每個用到音訊的行程一個，
//! 有「正在輸入」「正在輸出」兩個旗標）與 CoreMediaIO 的相機裝置（只知道有沒有程式在用，不知道是誰）。都不需要權限，
//! 也不會跳出麥克風或相機的授權詢問，因為只問狀態、不開裝置。

use std::ffi::c_void;

use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use osview_model::AvUsage;

use crate::procs::app_name;

type ObjectId = u32;

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(obj: ObjectId, addr: *const PropertyAddress, qsize: u32, qdata: *const c_void, size: *mut u32) -> i32;
    fn AudioObjectGetPropertyData(obj: ObjectId, addr: *const PropertyAddress, qsize: u32, qdata: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
}

#[link(name = "CoreMediaIO", kind = "framework")]
unsafe extern "C" {
    fn CMIOObjectGetPropertyDataSize(obj: ObjectId, addr: *const PropertyAddress, qsize: u32, qdata: *const c_void, size: *mut u32) -> i32;
    fn CMIOObjectGetPropertyData(obj: ObjectId, addr: *const PropertyAddress, qsize: u32, qdata: *const c_void, size: u32, used: *mut u32, data: *mut c_void) -> i32;
}

const fn fourcc(s: &[u8; 4]) -> u32 {
    (s[0] as u32) << 24 | (s[1] as u32) << 16 | (s[2] as u32) << 8 | s[3] as u32
}

/// kAudioObjectSystemObject、kCMIOObjectSystemObject 都是 1。
const SYSTEM_OBJECT: ObjectId = 1;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const PROCESS_LIST: u32 = fourcc(b"prs#");
const PROCESS_PID: u32 = fourcc(b"ppid");
const PROCESS_RUNNING_INPUT: u32 = fourcc(b"piri");
const PROCESS_RUNNING_OUTPUT: u32 = fourcc(b"piro");
const CMIO_DEVICES: u32 = fourcc(b"dev#");
const CMIO_RUNNING_SOMEWHERE: u32 = fourcc(b"gone");
const CMIO_NAME: u32 = fourcc(b"lnam");

fn addr(selector: u32) -> PropertyAddress {
    PropertyAddress { selector, scope: SCOPE_GLOBAL, element: 0 }
}

/// CoreAudio 物件的一個屬性讀成 T 的陣列；讀不到時空的。
fn audio_array<T: Copy + Default>(obj: ObjectId, selector: u32) -> Vec<T> {
    let a = addr(selector);
    let mut size = 0u32;
    if unsafe { AudioObjectGetPropertyDataSize(obj, &a, 0, std::ptr::null(), &mut size) } != 0 || size == 0 {
        return Vec::new();
    }
    let mut out = vec![T::default(); size as usize / std::mem::size_of::<T>()];
    let ok = unsafe { AudioObjectGetPropertyData(obj, &a, 0, std::ptr::null(), &mut size, out.as_mut_ptr() as *mut c_void) } == 0;
    if !ok {
        return Vec::new();
    }
    out.truncate(size as usize / std::mem::size_of::<T>());
    out
}

/// 【行為】讀一次：哪些 App 正在用麥克風、哪些在播放聲音（依名稱排序、不重複），以及每台相機有沒有程式在用。
///   讀不到（例如 macOS 太舊沒有行程物件）的部分是空的。約數毫秒，第一次呼叫會載入相機外掛、比較久。
pub(crate) fn read_av_usage() -> AvUsage {
    let mut mic = Vec::new();
    let mut playing = Vec::new();
    for p in audio_array::<ObjectId>(SYSTEM_OBJECT, PROCESS_LIST) {
        let Some(pid) = audio_array::<i32>(p, PROCESS_PID).first().copied() else { continue };
        let flag = |sel| audio_array::<u32>(p, sel).first().is_some_and(|v| *v != 0);
        if flag(PROCESS_RUNNING_INPUT) {
            mic.push(app_name(pid));
        }
        if flag(PROCESS_RUNNING_OUTPUT) {
            playing.push(app_name(pid));
        }
    }
    for list in [&mut mic, &mut playing] {
        list.sort();
        list.dedup();
    }
    AvUsage { mic_apps: mic, playing_apps: playing, cameras: cameras() }
}

/// 每台相機的（名稱, 是否有程式在用）。
fn cameras() -> Vec<(String, bool)> {
    let a = addr(CMIO_DEVICES);
    let mut size = 0u32;
    if unsafe { CMIOObjectGetPropertyDataSize(SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size) } != 0 || size == 0 {
        return Vec::new();
    }
    let mut devs = vec![0 as ObjectId; size as usize / std::mem::size_of::<ObjectId>()];
    let mut used = 0u32;
    if unsafe { CMIOObjectGetPropertyData(SYSTEM_OBJECT, &a, 0, std::ptr::null(), size, &mut used, devs.as_mut_ptr() as *mut c_void) } != 0 {
        return Vec::new();
    }
    devs.truncate(used as usize / std::mem::size_of::<ObjectId>());
    devs.iter()
        .map(|&d| {
            let mut running = 0u32;
            let mut got = 0u32;
            let ra = addr(CMIO_RUNNING_SOMEWHERE);
            unsafe { CMIOObjectGetPropertyData(d, &ra, 0, std::ptr::null(), 4, &mut got, &mut running as *mut u32 as *mut c_void) };
            let mut name: CFStringRef = std::ptr::null();
            let na = addr(CMIO_NAME);
            let ok = unsafe {
                CMIOObjectGetPropertyData(d, &na, 0, std::ptr::null(), std::mem::size_of::<CFStringRef>() as u32, &mut got, &mut name as *mut CFStringRef as *mut c_void)
            } == 0;
            // 名稱是 Create 規則（呼叫端要釋放），交給 CFString 的 Drop
            let name = if ok && !name.is_null() { unsafe { CFString::wrap_under_create_rule(name) }.to_string() } else { "相機".to_string() };
            (name, running != 0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_matches_header_values() {
        assert_eq!(PROCESS_LIST, 0x7072_7323); // 'prs#'
        assert_eq!(SCOPE_GLOBAL, 0x676c_6f62); // 'glob'
    }

    /// 播一段聲音時，afplay 要出現在「播放聲音」裡；順便量一次讀取要多久。
    #[test]
    fn detects_a_process_playing_sound() {
        let _ = read_av_usage(); // 第一次會載入相機外掛，不計時
        let mut child = std::process::Command::new("/usr/bin/afplay")
            .args(["-v", "0.02", "/System/Library/Sounds/Submarine.aiff"])
            .spawn()
            .expect("afplay 跑不起來");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let t = std::time::Instant::now();
        let u = read_av_usage();
        eprintln!("讀一次 {:?}：{u:?}", t.elapsed());
        let _ = child.wait();
        assert!(u.playing_apps.iter().any(|n| n == "afplay"), "沒抓到 afplay：{u:?}");
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-14 M4 Mac mini 實測：33 個音訊行程物件；afplay 播放時兩個 afplay 行程都是 piro=1，Zen 播影片時也是。
//   Jesse 幫忙驗證：開 Photo Booth 時相機 gone=1（只預覽不會開麥克風，piri 都是 0）；語音備忘錄錄音時 VoiceMemos 的 piri=1、piro=1。
//   只問狀態不會跳授權詢問（要自己開裝置測才會跳，所以這兩項要請人幫忙）。外接 AVerMedia PW315 是唯一的相機。
//   讀一次 8～23 毫秒，相機在用時比較久；在感測器執行緒上每秒一次。
// #endregion
