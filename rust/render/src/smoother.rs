//! 把快照裡會跳動的數字換成「每個影格往最新取樣值平滑靠近」的顯示值。對應 C# 版 DisplaySmoother.cs。

use std::collections::HashMap;

use osview_core::Snapshot;

const TAU: f64 = 0.17;

/// 【職責】把取樣快照裡會跳動的數字，換成「每個影格往最新取樣值平滑靠近」的顯示值，
///   讓高取樣頻率時數字不會跳來跳去。歷史曲線不處理，維持真實取樣值。
/// 【生命週期】由 Dashboard 持有一個，每個影格呼叫一次 apply。
/// 【設計備註】追趕的時間常數約 0.17 秒（約 0.5 秒追上）。每個影格都處理全部指標，不只目前這一頁，
///   所以換頁時看到的已經是平滑後的現值，不會從很久以前的值滑過來。
#[derive(Default)]
pub struct DisplaySmoother {
    values: HashMap<String, f64>,
    last_time: Option<f64>,
    k: f64,
}

impl DisplaySmoother {
    /// 【何時能呼叫】每個影格一次，time 要遞增（秒，任意起點）；同一影格重複呼叫會讓數字多追一步。
    /// 【行為】回傳一份新快照：數值欄位是平滑後的顯示值，其餘欄位（靜態資訊、歷史、名稱、時間）與 s 相同。
    ///   第一次看到的指標、或從 None 變回有值的溫度，直接採用取樣值、不從 0 滑上來。
    pub fn apply(&mut self, s: &Snapshot, time: f64) -> Snapshot {
        // 第一個影格直接採用；時間倒退或間隔過長時夾住
        self.k = match self.last_time {
            None => 1.0,
            Some(last) => 1.0 - (-(time - last).clamp(0.0, 0.25) / TAU).exp(),
        };
        self.last_time = Some(time);

        let mut out = s.clone();
        let cpu = &mut out.cpu;
        cpu.total = self.f("cpu.total", cpu.total);
        for (i, v) in cpu.per_core.iter_mut().enumerate() { *v = self.f(&format!("cpu.core.{i}"), *v); }
        cpu.speed_ghz = self.d("cpu.speed", cpu.speed_ghz);
        cpu.processes = self.d("cpu.procs", cpu.processes as f64).round() as u32;
        cpu.threads = self.d("cpu.threads", cpu.threads as f64).round() as u32;
        cpu.handles = self.d("cpu.handles", cpu.handles as f64).round() as u32;
        cpu.package_temp = self.n("cpu.pkgtemp", cpu.package_temp);
        for (i, v) in cpu.core_temps.iter_mut().enumerate() { *v = self.n(&format!("cpu.coretemp.{i}"), *v); }

        let m = &mut out.memory;
        m.in_use = self.l("mem.inuse", m.in_use);
        m.available = self.l("mem.avail", m.available);
        m.committed = self.l("mem.commit", m.committed);
        m.commit_limit = self.l("mem.commitlimit", m.commit_limit);
        m.cached = self.l("mem.cached", m.cached);
        m.modified = self.l("mem.modified", m.modified);
        m.standby = self.l("mem.standby", m.standby);
        m.free = self.l("mem.free", m.free);
        m.paged_pool = self.l("mem.paged", m.paged_pool);
        m.non_paged_pool = self.l("mem.nonpaged", m.non_paged_pool);

        for d in &mut out.disks {
            d.active = self.f(&format!("disk.{}.active", d.index), d.active);
            d.avg_response_ms = self.d(&format!("disk.{}.resp", d.index), d.avg_response_ms);
            d.read_bps = self.d(&format!("disk.{}.read", d.index), d.read_bps);
            d.write_bps = self.d(&format!("disk.{}.write", d.index), d.write_bps);
        }
        for n in &mut out.nics {
            n.send_bps = self.d(&format!("net.{}.send", n.key), n.send_bps);
            n.recv_bps = self.d(&format!("net.{}.recv", n.key), n.recv_bps);
        }
        for g in &mut out.gpus {
            g.usage = self.f(&format!("gpu.{}.usage", g.index), g.usage);
            for e in &mut g.engines { e.usage = self.f(&format!("gpu.{}.eng.{}", g.index, e.engine_type), e.usage); }
            g.dedicated_used = self.l(&format!("gpu.{}.ded", g.index), g.dedicated_used);
            g.shared_used = self.l(&format!("gpu.{}.shared", g.index), g.shared_used);
            g.temp = self.n(&format!("gpu.{}.temp", g.index), g.temp);
        }
        if let Some(p) = &mut out.npu {
            p.usage = self.f("npu.usage", p.usage);
            p.shared_used = self.l("npu.shared", p.shared_used);
        }
        out
    }

    fn d(&mut self, key: &str, target: f64) -> f64 {
        if target.is_nan() { return target; }
        let v = match self.values.get(key) {
            Some(&prev) if !prev.is_nan() => prev + (target - prev) * self.k,
            _ => target,
        };
        self.values.insert(key.to_string(), v);
        v
    }

    fn f(&mut self, key: &str, target: f32) -> f32 { self.d(key, target as f64) as f32 }

    fn l(&mut self, key: &str, target: u64) -> u64 { self.d(key, target as f64).round().max(0.0) as u64 }

    fn n(&mut self, key: &str, target: Option<f32>) -> Option<f32> {
        match target {
            // 讀不到時忘掉舊值，下次有值時直接採用
            None => { self.values.remove(key); None }
            Some(t) => Some(self.f(key, t)),
        }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 Jesse 要求高取樣頻率時「數字平滑移動」，數字（含 CPU 頁核心卡片外框亮度）都經過這裡；曲線刻意不平滑。
//   Snapshot 或各 Sample 加了新的數值欄位，要在這裡補上，否則那個數字會照樣跳。
// #endregion
