using OSView.Sampling;

namespace OSView.Rendering;

/// <summary>
/// 【職責】把取樣快照裡會跳動的數字，換成「每個畫面影格往最新取樣值平滑靠近」的顯示值，
///   讓高取樣頻率時數字不會跳來跳去。歷史曲線不處理，維持真實取樣值。
/// 【生命週期】由 Dashboard 持有一顆，每個影格呼叫一次 Apply。
/// 【執行緒】只在 UI 執行緒使用，不可多執行緒同時呼叫。
/// 【設計備註】追趕的時間常數約 0.17 秒（約 0.5 秒追上）。每個影格都處理全部指標，不只目前這一頁，
///   所以換頁時看到的已經是平滑後的現值，不會從很久以前的值滑過來。
/// </summary>
internal sealed class DisplaySmoother
{
    private const double Tau = 0.17;

    private readonly Dictionary<string, double> _values = [];
    private double _lastTime = double.NaN;
    private double _k = 1;

    /// <summary>
    /// 【何時能呼叫】每個影格一次，time 要遞增（秒，任意起點）；同一影格重複呼叫會讓數字多追一步。
    /// 【行為】回傳一份新快照：數值欄位是平滑後的顯示值，其餘欄位（靜態資訊、歷史、名稱、時間）與 s 相同。
    ///   第一次看到的指標、或從 null 變回有值的溫度，直接採用取樣值、不從 0 滑上來。
    /// </summary>
    public SystemSnapshot Apply(SystemSnapshot s, double time)
    {
        // 第一個影格直接採用；時間倒退或間隔過長時夾住
        _k = double.IsNaN(_lastTime) ? 1 : 1 - Math.Exp(-Math.Clamp(time - _lastTime, 0, 0.25) / Tau);
        _lastTime = time;

        var cpu = s.Cpu;
        var smoothedCpu = cpu with
        {
            Total = F("cpu.total", cpu.Total),
            PerCore = cpu.PerCore.Select((v, i) => F($"cpu.core.{i}", v)).ToArray(),
            SpeedGHz = D("cpu.speed", cpu.SpeedGHz),
            Processes = (int)Math.Round(D("cpu.procs", cpu.Processes)),
            Threads = (int)Math.Round(D("cpu.threads", cpu.Threads)),
            Handles = (int)Math.Round(D("cpu.handles", cpu.Handles)),
            PackageTemp = N("cpu.pkgtemp", cpu.PackageTemp),
            CoreTemps = cpu.CoreTemps.Select((v, i) => N($"cpu.coretemp.{i}", v)).ToArray(),
        };

        var m = s.Memory;
        var smoothedMem = m with
        {
            InUse = L("mem.inuse", m.InUse),
            Available = L("mem.avail", m.Available),
            Committed = L("mem.commit", m.Committed),
            CommitLimit = L("mem.commitlimit", m.CommitLimit),
            Cached = L("mem.cached", m.Cached),
            Modified = L("mem.modified", m.Modified),
            Standby = L("mem.standby", m.Standby),
            Free = L("mem.free", m.Free),
            PagedPool = L("mem.paged", m.PagedPool),
            NonPagedPool = L("mem.nonpaged", m.NonPagedPool),
        };

        var disks = s.Disks.Select(d => d with
        {
            Active = F($"disk.{d.Index}.active", d.Active),
            AvgResponseMs = D($"disk.{d.Index}.resp", d.AvgResponseMs),
            ReadBps = D($"disk.{d.Index}.read", d.ReadBps),
            WriteBps = D($"disk.{d.Index}.write", d.WriteBps),
        }).ToList();

        var nics = s.Nics.Select(n => n with
        {
            SendBps = D($"net.{n.Key}.send", n.SendBps),
            RecvBps = D($"net.{n.Key}.recv", n.RecvBps),
        }).ToList();

        var gpus = s.Gpus.Select(g => g with
        {
            Usage = F($"gpu.{g.Index}.usage", g.Usage),
            Engines = g.Engines.Select(e => e with { Usage = F($"gpu.{g.Index}.eng.{e.Type}", e.Usage) }).ToList(),
            DedicatedUsed = L($"gpu.{g.Index}.ded", g.DedicatedUsed),
            SharedUsed = L($"gpu.{g.Index}.shared", g.SharedUsed),
            Temp = N($"gpu.{g.Index}.temp", g.Temp),
        }).ToList();

        var npu = s.Npu is { } p ? p with { Usage = F("npu.usage", p.Usage), SharedUsed = L("npu.shared", p.SharedUsed) } : null;

        return new SystemSnapshot
        {
            WindowSeconds = s.WindowSeconds,
            SamplesPerSecond = s.SamplesPerSecond,
            Time = s.Time,
            Static = s.Static,
            Cpu = smoothedCpu,
            Memory = smoothedMem,
            Disks = disks,
            Nics = nics,
            Gpus = gpus,
            Npu = npu,
            History = s.History,
        };
    }

    private double D(string key, double target)
    {
        if (double.IsNaN(target)) return target;
        double v = _values.TryGetValue(key, out var prev) && !double.IsNaN(prev) ? prev + (target - prev) * _k : target;
        _values[key] = v;
        return v;
    }

    private float F(string key, float target) => (float)D(key, target);

    private long L(string key, long target) => (long)Math.Round(D(key, target));

    private float? N(string key, float? target)
    {
        if (target is not float t)
        {
            // 讀不到時忘掉舊值，下次有值時直接採用
            _values.Remove(key);
            return null;
        }
        return F(key, t);
    }
}

#region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 Jesse 要求高取樣頻率時「數字平滑移動」，所以數字（含 CPU 頁核心卡片的外框亮度）都經過這裡；
//   曲線刻意不平滑，維持真實取樣值。SystemSnapshot 或各 Sample record 加了新的數值欄位，要在這裡補上，否則那個數字會照樣跳。
#endregion
