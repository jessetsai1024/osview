//! 各行程的網路用量：背景執行緒反覆跑 `nettop -P -L 1 -x -J bytes_in,bytes_out`（不需權限，root 行程也列得出來），
//! 用前後兩次快照的累計位元組算出每秒收送多少。nettop 一次要約 5 秒才回來（這段時間幾乎不吃 CPU），所以約每 5 秒更新一次。

use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// pid → （收, 送）位元組/秒。
pub(crate) type NetRates = HashMap<i32, (f64, f64)>;
/// pid → （累計收, 累計送）位元組。
type Totals = HashMap<i32, (u64, u64)>;
/// pid → nettop 給的行程名稱（最多 15 字，會被截斷）。
pub(crate) type NetNames = HashMap<i32, String>;

/// 【職責】在自己的背景執行緒上定期量各行程的網路收送速率，給 ProcTracker 每秒來拿最近一份。
/// 【生命週期】start 時開執行緒；第一份速率要等兩次快照（約 10 秒）之後才有，之前 rates 是空的。
///   Drop 時通知執行緒停下（正在跑的那次 nettop 會跑完才結束，不等它）。
/// 【執行緒】rates 可從任何執行緒呼叫，不會等 nettop。
/// 【設計備註】不用 nettop 的持續模式（-L 0）：實測不管每 1 秒還是每 5 秒輸出，nettop 都一直吃約 133% CPU；
///   每次只拍一張快照（-L 1）則幾乎不吃 CPU，代價是更新慢。
pub(crate) struct NetProcReader {
    latest: Arc<Mutex<(NetRates, NetNames)>>,
    stop: Arc<AtomicBool>,
}

impl NetProcReader {
    /// 【行為】開背景執行緒開始量；nettop 跑不起來時執行緒每 30 秒重試一次，rates 一直是空的。
    pub fn start() -> NetProcReader {
        let latest = Arc::new(Mutex::new((NetRates::new(), NetNames::new())));
        let stop = Arc::new(AtomicBool::new(false));
        let (l, s) = (latest.clone(), stop.clone());
        let spawned = std::thread::Builder::new().name("osview-netproc".into()).spawn(move || {
            let mut prev: Option<(Totals, Instant)> = None;
            while !s.load(Ordering::Relaxed) {
                let Some((cur, names)) = snapshot() else {
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                };
                let now = Instant::now();
                if let Some((p, t)) = &prev {
                    let r = rates(p, &cur, now.duration_since(*t).as_secs_f64());
                    let names = names.into_iter().filter(|(pid, _)| r.contains_key(pid)).collect();
                    *l.lock().unwrap() = (r, names);
                }
                prev = Some((cur, now));
            }
        });
        if spawned.is_err() {
            stop.store(true, Ordering::Relaxed);
        }
        NetProcReader { latest, stop }
    }

    /// 最近一份各行程的（收, 送）位元組/秒，以及這些行程在 nettop 裡的名稱（查不到路徑時拿來當名字）；
    ///   只列這段時間有收送的行程，還沒量到時兩個都是空的。
    pub fn rates(&self) -> (NetRates, NetNames) {
        self.latest.lock().unwrap().clone()
    }
}

impl Drop for NetProcReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// 跑一次 nettop，回傳 pid → （累計收, 累計送）位元組與 pid → 名稱；跑不起來或結束碼不是 0 時 None。
fn snapshot() -> Option<(Totals, NetNames)> {
    let out = Command::new("/usr/bin/nettop").args(["-P", "-L", "1", "-x", "-J", "bytes_in,bytes_out"]).output().ok()?;
    out.status.success().then(|| parse(&String::from_utf8_lossy(&out.stdout)))
}

/// nettop 的 CSV：每行「名稱.pid,收,送,」，第一行是標題「,bytes_in,bytes_out,」。名稱本身可能有點（例如「2.1.346.61253」），
/// 所以 pid 取最後一個點後面；名稱裡有逗號時從右邊切也不會錯。
fn parse(text: &str) -> (Totals, NetNames) {
    let (mut out, mut names) = (HashMap::new(), HashMap::new());
    for line in text.lines() {
        let line = line.trim_end().trim_end_matches(',');
        let mut fields = line.rsplitn(3, ',');
        let (Some(sent), Some(recv), Some(who)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let Some((name, pid)) = who.rsplit_once('.').and_then(|(n, p)| Some((n, p.parse::<i32>().ok()?))) else { continue };
        let (Ok(recv), Ok(sent)) = (recv.parse::<u64>(), sent.parse::<u64>()) else { continue };
        let e = out.entry(pid).or_insert((0, 0));
        e.0 += recv;
        e.1 += sent;
        names.insert(pid, name.to_string());
    }
    (out, names)
}

/// 兩次快照之間各 pid 的速率；上一次沒有的 pid（剛開的行程）跳過，累計變小（連線關掉）的那一邊當 0，兩邊都是 0 的不列。
fn rates(prev: &Totals, cur: &Totals, secs: f64) -> NetRates {
    if secs <= 0.0 {
        return NetRates::new();
    }
    cur.iter()
        .filter_map(|(pid, (r, s))| {
            let (pr, ps) = prev.get(pid)?;
            let rate = (r.saturating_sub(*pr) as f64 / secs, s.saturating_sub(*ps) as f64 / secs);
            (rate.0 > 0.0 || rate.1 > 0.0).then_some((*pid, rate))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_names_with_dots_and_skips_header() {
        let text = ",bytes_in,bytes_out,\nlaunchd.1,0,0,\n2.1.346.61253,214225,55784114,\n地牛Wake Up!.1136,2989191,6121797,\nbroken line\n";
        let (m, names) = parse(text);
        assert_eq!(names.get(&61253).map(String::as_str), Some("2.1.346"));
        assert_eq!(m.get(&61253), Some(&(214225, 55784114)));
        assert_eq!(m.get(&1136), Some(&(2989191, 6121797)));
        assert_eq!(m.get(&1), Some(&(0, 0)));
        assert_eq!(m.len(), 3);
    }

    #[test]
    fn rates_skip_new_and_idle_processes() {
        let prev = HashMap::from([(1, (100, 100)), (2, (500, 500)), (3, (10, 10))]);
        let cur = HashMap::from([(1, (600, 100)), (2, (400, 900)), (3, (10, 10)), (4, (999, 999))]);
        let r = rates(&prev, &cur, 5.0);
        assert_eq!(r.get(&1), Some(&(100.0, 0.0)));
        assert_eq!(r.get(&2), Some(&(0.0, 80.0)));
        assert!(!r.contains_key(&3) && !r.contains_key(&4));
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-14 M4 Mac mini 實測：nettop -L 0（持續輸出）不管 -s 1 還是 -s 5、有沒有 -d，都穩定吃約 133% CPU（13 秒用掉 13.3 秒 CPU）。
//   -L 1 一次約 5.0 秒才結束（-s 1 也一樣），CPU 只有約 0.01 秒。所以用反覆拍快照，別改回持續模式。
//   量 CPU 時注意：`eval "..." &` 的 $! 是外層 shell，不是 nettop，會量到 0 而且 kill 不到它。
// 2026-12-14 不需權限就列得出 root 行程（launchd、mDNSResponder、apsd）；名稱最多 15 字會被截斷，所以只拿 pid、名稱另外查。
// #endregion
