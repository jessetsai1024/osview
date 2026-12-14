//! Time Machine 狀態：跑內建的 `tmutil`（不需權限）。`status -X` 給「是否在備份、哪個階段、完成幾成」（約 17 毫秒），
//! `latestbackup` 給最近一次備份的路徑（約 75 毫秒，從資料夾名稱讀時間），`destinationinfo -X` 給目的地的掛載點。
//! 感測器執行緒每秒呼叫 TimeMachineTracker::read，裡面自己決定多久真的重讀一次。

use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use core_foundation_sys::base::{kCFAllocatorDefault, CFRelease, CFTypeRef};
use core_foundation_sys::data::CFDataCreate;
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::propertylist::CFPropertyListCreateWithData;
use osview_model::TimeMachineInfo;

use crate::disks::physical_disk_of;
use crate::ffi::*;

/// 備份狀態多久重讀一次。
const STATUS_INTERVAL: Duration = Duration::from_secs(5);
/// 最近一次備份時間與目的地多久重讀一次（備份剛結束時也會立刻重讀）。
const SLOW_INTERVAL: Duration = Duration::from_secs(60);

/// 【職責】快取 tmutil 的結果，讓感測器執行緒每秒都能拿到最新的 Time Machine 狀態，又不用每秒跑三個指令。
/// 【生命週期】感測器執行緒建一個；第一次 read 三樣都讀。
/// 【執行緒】只在感測器執行緒上用，外層有 Mutex。
pub(crate) struct TimeMachineTracker {
    status: Option<(Instant, Status)>,
    slow: Option<(Instant, Slow)>,
}

/// 比較少變的部分：最近一次備份時間、目的地掛載點、目的地所在的實體磁碟。
#[derive(Clone, Default)]
struct Slow {
    last_backup: Option<SystemTime>,
    destination: Option<String>,
    disk_index: Option<u32>,
}

/// tmutil status 的重點欄位。
#[derive(Clone, Default)]
struct Status {
    running: bool,
    phase: Option<String>,
    percent: Option<f32>,
    remaining_secs: Option<f64>,
    copied_bytes: Option<u64>,
}

impl TimeMachineTracker {
    /// 建立空的追蹤器。
    pub fn new() -> TimeMachineTracker {
        TimeMachineTracker { status: None, slow: None }
    }

    /// 【行為】回傳目前的 Time Machine 狀態：備份狀態每 STATUS_INTERVAL 重讀，最近一次備份時間、目的地與它所在的實體磁碟
    ///   每 SLOW_INTERVAL 重讀，備份剛從「進行中」變成「沒在備份」時也立刻重讀。tmutil 跑不起來、或這台沒設定 Time Machine
    ///   （沒有目的地也沒有任何備份）時 None。
    pub fn read(&mut self) -> Option<TimeMachineInfo> {
        let was_running = self.status.as_ref().is_some_and(|(_, s)| s.running);
        if self.status.as_ref().is_none_or(|(t, _)| t.elapsed() >= STATUS_INTERVAL) {
            self.status = Some((Instant::now(), read_status().unwrap_or_default()));
        }
        let status = self.status.as_ref().map(|(_, s)| s.clone()).unwrap_or_default();
        let just_finished = was_running && !status.running;
        if just_finished || self.slow.as_ref().is_none_or(|(t, _)| t.elapsed() >= SLOW_INTERVAL) {
            let destination = read_destination();
            let disk_index = destination.as_deref().and_then(physical_disk_of);
            self.slow = Some((Instant::now(), Slow { last_backup: read_latest_backup(), destination, disk_index }));
        }
        let Slow { last_backup, destination, disk_index } = self.slow.as_ref().map(|(_, s)| s.clone())?;
        if destination.is_none() && last_backup.is_none() && !status.running {
            return None;
        }
        Some(TimeMachineInfo {
            running: status.running,
            phase: status.phase,
            percent: status.percent,
            remaining_secs: status.remaining_secs,
            copied_bytes: status.copied_bytes,
            last_backup,
            destination,
            disk_index,
        })
    }
}

/// 跑一個指令、把 stdout 的 XML plist 解析成 CFDictionary 交給 f；跑不起來、不是 dict 時 None。
fn with_plist<T>(args: &[&str], f: impl FnOnce(CFDictionaryRef) -> T) -> Option<T> {
    let out = Command::new("/usr/bin/tmutil").args(args).output().ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    unsafe {
        let data = CFDataCreate(kCFAllocatorDefault, out.stdout.as_ptr(), out.stdout.len() as isize);
        if data.is_null() {
            return None;
        }
        let plist = CFPropertyListCreateWithData(kCFAllocatorDefault, data, 0, std::ptr::null_mut(), std::ptr::null_mut());
        CFRelease(data as CFTypeRef);
        if plist.is_null() {
            return None;
        }
        let result = is_dict(plist).then(|| f(plist as CFDictionaryRef));
        CFRelease(plist);
        result
    }
}

/// 數字欄位：有的版本是數字、有的是字串（「0.45」）。
fn number(v: CFTypeRef) -> Option<f64> {
    cf_f64(v).or_else(|| cf_string(v).and_then(|s| s.trim().parse().ok()))
}

fn read_status() -> Option<Status> {
    with_plist(&["status", "-X"], |d| {
        let running = cf_bool(dict_get(d, "Running")).or_else(|| cf_i64(dict_get(d, "Running")).map(|v| v != 0)).unwrap_or(false);
        let progress = dict_get(d, "Progress");
        let from_progress = |k: &str| if is_dict(progress) { number(dict_get(progress as CFDictionaryRef, k)) } else { None };
        // Percent 是 0～1；沒在備份時是 -1
        let percent = number(dict_get(d, "Percent")).or_else(|| from_progress("Percent")).filter(|p| (0.0..=1.0).contains(p)).map(|p| (p * 100.0) as f32);
        Status {
            running,
            phase: cf_string(dict_get(d, "BackupPhase")).filter(|_| running),
            percent: percent.filter(|_| running),
            remaining_secs: from_progress("TimeRemaining").filter(|s| *s > 0.0 && running),
            copied_bytes: from_progress("bytes").filter(|b| *b >= 0.0 && running).map(|b| b as u64),
        }
    })
}

/// 第一個目的地的掛載點；沒設定或沒掛上時 None。
fn read_destination() -> Option<String> {
    with_plist(&["destinationinfo", "-X"], |d| {
        let list = dict_get(d, "Destinations");
        let mut mount = None;
        array_for_each(list as core_foundation_sys::array::CFArrayRef, |item| {
            if mount.is_none() && is_dict(item) {
                mount = cf_string(dict_get(item as CFDictionaryRef, "MountPoint"));
            }
        });
        mount
    })
    .flatten()
}

/// 最近一次備份完成的時間：路徑最後一段是「2026-12-14-182533.backup」（本地時間）。
fn read_latest_backup() -> Option<SystemTime> {
    let out = Command::new("/usr/bin/tmutil").arg("latestbackup").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let name = text.trim().trim_end_matches('/').rsplit('/').next()?;
    parse_backup_name(name)
}

/// 「2026-12-14-182533.backup」換成 SystemTime（當作本地時間）；格式不對時 None。
fn parse_backup_name(name: &str) -> Option<SystemTime> {
    let stem = name.strip_suffix(".backup").unwrap_or(name);
    let parts: Vec<&str> = stem.split('-').collect();
    let [y, mo, d, hms] = parts.as_slice() else { return None };
    if hms.len() != 6 {
        return None;
    }
    let num = |s: &str| s.parse::<i32>().ok();
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = num(y)? - 1900;
    tm.tm_mon = num(mo)? - 1;
    tm.tm_mday = num(d)?;
    tm.tm_hour = num(&hms[0..2])?;
    tm.tm_min = num(&hms[2..4])?;
    tm.tm_sec = num(&hms[4..6])?;
    tm.tm_isdst = -1;
    let t = unsafe { libc::mktime(&mut tm) };
    (t > 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(t as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_backup_folder_name() {
        let t = parse_backup_name("2026-12-14-182533.backup").unwrap();
        let back = parse_backup_name("2026-12-14-182534.backup").unwrap();
        assert_eq!(back.duration_since(t).unwrap(), Duration::from_secs(1));
        assert!(parse_backup_name("Latest").is_none());
        assert!(parse_backup_name("2026-12-14.backup").is_none());
    }

    /// 這台設定了 Time Machine 時讀得到目的地或最近一次備份；沒設定的機器只印出來。
    #[test]
    fn reads_current_state() {
        let mut t = TimeMachineTracker::new();
        let start = Instant::now();
        eprintln!("{:?}（{:?}）", t.read(), start.elapsed());
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-14 M4 Mac mini 實測（沒在備份時）：status -X 只有 ClientID、Percent（real -1）、Running（false）；
//   latestbackup 回「/Volumes/.timemachine/<UUID>/2026-12-14-182533.backup/2026-12-14-182533.backup」；
//   destinationinfo 的 Kind 是 Local、MountPoint 是 /Volumes/TimeMachine（外接 Kingston 的 APFS 磁碟區）。
// 2026-12-14 Jesse 同意後 tmutil startbackup 實測（約 25 秒）：階段 Starting → PreparingSourceVolumes → FindingChanges
//   （ChangedItemCount 22013）→ Copying → ThinningPostBackup → 結束。外層 Percent 在非複製階段是 -1、複製時整個不見；
//   複製時進度在 Progress：Percent（0～1）0 → 0.19 → 0.45 → 0.50 就結束，bytes 460 MB、totalBytes 226 GB（不是這次要複製的量）。
//   這次沒有 TimeRemaining。所以畫面同時給百分比和「已複製」，別只靠百分比。
// #endregion
