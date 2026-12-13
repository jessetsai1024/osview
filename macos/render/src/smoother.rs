//! 把快照裡會跳動的數字換成「每個影格往最新取樣值平滑靠近」的顯示值。從 Windows Rust 版移植，欄位換成 Mac 的。

use std::collections::HashMap;

use osview_model::{Snapshot, TempPair};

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
    /// 【行為】回傳一份新快照：數值欄位是平滑後的顯示值，其餘欄位（靜態資訊、歷史、名稱、時間、列舉狀態）與 s 相同。
    ///   第一次看到的指標、或從 None 變回有值的欄位，直接採用取樣值、不從 0 滑上來。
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
        if let Some(m) = &mut cpu.core_mhz {
            for (i, v) in m.iter_mut().enumerate() { *v = self.z(&format!("cpu.mhz.{i}"), *v); }
        }
        cpu.p_cluster_mhz = cpu.p_cluster_mhz.map(|m| self.z("cpu.pmhz", m));
        cpu.e_cluster_mhz = cpu.e_cluster_mhz.map(|m| self.z("cpu.emhz", m));
        cpu.processes = self.d("cpu.procs", cpu.processes as f64).round() as u32;
        cpu.threads = self.n("cpu.threads", cpu.threads.map(|t| t as f32)).map(|t| t.round() as u32);
        cpu.p_temp = self.t("cpu.ptemp", cpu.p_temp);
        cpu.e_temp = self.t("cpu.etemp", cpu.e_temp);
        cpu.power_w = self.n("cpu.power", cpu.power_w);

        let m = &mut out.memory;
        m.app = self.l("mem.app", m.app);
        m.wired = self.l("mem.wired", m.wired);
        m.compressed = self.l("mem.compressed", m.compressed);
        m.cached_files = self.l("mem.cached", m.cached_files);
        m.free = self.l("mem.free", m.free);
        m.swap_used = self.l("mem.swap", m.swap_used);
        m.compress_bps = self.d("mem.compress", m.compress_bps);
        m.decompress_bps = self.d("mem.decompress", m.decompress_bps);
        m.swapin_bps = self.d("mem.swapin", m.swapin_bps);
        m.swapout_bps = self.d("mem.swapout", m.swapout_bps);

        for d in &mut out.disks {
            d.active = self.f(&format!("disk.{}.active", d.index), d.active);
            d.avg_response_ms = self.d(&format!("disk.{}.resp", d.index), d.avg_response_ms);
            d.read_bps = self.d(&format!("disk.{}.read", d.index), d.read_bps);
            d.write_bps = self.d(&format!("disk.{}.write", d.index), d.write_bps);
            d.temp = self.n(&format!("disk.{}.temp", d.index), d.temp);
        }
        for n in &mut out.nics {
            n.send_bps = self.d(&format!("net.{}.send", n.key), n.send_bps);
            n.recv_bps = self.d(&format!("net.{}.recv", n.key), n.recv_bps);
        }
        if let Some(g) = &mut out.gpu {
            g.usage = self.f("gpu.usage", g.usage);
            g.renderer = self.f("gpu.renderer", g.renderer);
            g.tiler = self.f("gpu.tiler", g.tiler);
            g.memory_used = self.l("gpu.mem", g.memory_used);
            g.mhz = self.n("gpu.mhz", g.mhz);
            g.power_w = self.n("gpu.power", g.power_w);
            g.temp = self.t("gpu.temp", g.temp);
        }
        if let Some(a) = &mut out.ane {
            a.activity = self.f("ane.activity", a.activity);
        }
        let p = &mut out.power;
        p.system_w = self.n("power.system", p.system_w);
        p.fan_rpm = self.n("power.fan", p.fan_rpm);
        p.memory_temp = self.t("power.memtemp", p.memory_temp);
        if let Some(b) = &mut out.battery {
            b.percent = self.f("battery.pct", b.percent);
            b.voltage = self.f("battery.voltage", b.voltage);
            b.amperage_ma = self.f("battery.amperage", b.amperage_ma);
            b.temp = self.n("battery.temp", b.temp);
            b.adapter_input_w = self.n("battery.adapter", b.adapter_input_w);
            b.system_load_w = self.n("battery.load", b.system_load_w);
            b.adapter_loss_w = self.n("battery.loss", b.adapter_loss_w);
            for p in &mut b.ports {
                p.watts = self.f(&format!("battery.port.{}", p.index), p.watts);
                p.amps = self.f(&format!("battery.port.{}.amps", p.index), p.amps);
            }
        }
        if let Some(m) = &mut out.media {
            m.encode = self.f("media.encode", m.encode);
            m.decode = self.f("media.decode", m.decode);
            m.scaler = self.f("media.scaler", m.scaler);
        }
        for d in &mut out.displays {
            d.brightness = self.n(&format!("display.{}.brightness", d.id), d.brightness);
        }
        if let Some(b) = &mut out.bandwidth {
            b.total_gbps = self.f("bw.total", b.total_gbps);
            b.read_gbps = self.n("bw.read", b.read_gbps);
            b.write_gbps = self.n("bw.write", b.write_gbps);
            for u in &mut b.units {
                u.gbps = self.f(&format!("bw.unit.{}", u.name), u.gbps);
            }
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

    /// 時脈用：0 代表整段閒置，直接回 0 並忘掉舊值，下次有值時直接採用；不然閒置與忙碌交替時會滑出不存在的中間時脈。
    fn z(&mut self, key: &str, target: f32) -> f32 {
        if target <= 0.0 { self.values.remove(key); return target; }
        self.f(key, target)
    }

    fn n(&mut self, key: &str, target: Option<f32>) -> Option<f32> {
        match target {
            // 讀不到時忘掉舊值，下次有值時直接採用
            None => { self.values.remove(key); None }
            Some(t) => Some(self.f(key, t)),
        }
    }

    fn t(&mut self, key: &str, target: Option<TempPair>) -> Option<TempPair> {
        let avg = self.n(&format!("{key}.avg"), target.map(|t| t.avg));
        let max = self.n(&format!("{key}.max"), target.map(|t| t.max));
        avg.zip(max).map(|(avg, max)| TempPair { avg, max })
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 Jesse 要求高取樣頻率時「數字平滑移動」，數字（含 CPU 頁核心卡片外框亮度）都經過這裡；曲線刻意不平滑。
//   osview-model 的各 Sample 加了新的數值欄位，要在這裡補上，否則那個數字會照樣跳。
// 2026-12-13 時脈 0 代表「整段取樣都閒置」（M5 Air 的效能核心叢集約 95% 時間閒置），用 z 不平滑，避免顯示假的中間時脈。
// 2026-12-10 記憶體 total 與 pressure、磁碟容量這些不會跳的欄位刻意不平滑。
// #endregion
