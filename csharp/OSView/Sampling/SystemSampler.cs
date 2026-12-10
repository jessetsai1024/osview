using System.Diagnostics;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using LibreHardwareMonitor.Hardware;
using OSView.Native;

namespace OSView.Sampling;

/// <summary>
/// 【職責】在背景執行緒上依 SamplesPerSecond 的頻率取樣所有資料來源
///   （PDH、GlobalMemoryStatusEx、LibreHardwareMonitor），組成不可變的 SystemSnapshot 並發佈。
///   畫面端只讀 Latest，不需要知道任何資料來源。
/// 【生命週期】主視窗建一顆，Start 之後長駐；Dispose 會停掉取樣執行緒並關閉 LHM。
/// 【執行緒】取樣在自己的背景執行緒上；LHM 溫度另有一條執行緒每秒更新一次，取樣時只讀它最近的結果、不等它；
///   Latest 可從任何執行緒讀；Updated 事件在取樣執行緒上觸發。
///   快照的 Time 是排定的取樣時刻（不是實際完成時刻），兩份快照的 Time 間隔固定，畫面據此等速捲動。
/// 【設計備註】LHM 的 Computer.Open 可能很慢（要載入驅動模組），放在另一個工作上開，開好之前溫度一律是 null，
///   這樣第一個畫面不必等它。沒有管理員權限或沒裝 PawnIO 時，CPU 溫度維持 null，不會變成 0。
///   LHM 只每秒更新一次（溫度變化慢，而它每次要更新所有感測器、本機約 115 毫秒），其他來源每次取樣都讀。
/// </summary>
internal sealed class SystemSampler : IDisposable
{
    private static readonly string[] EnginePreference = ["3D", "Copy", "VideoEncode", "VideoDecode", "VideoProcessing", "Compute"];

    private readonly Thread _thread;
    private readonly CancellationTokenSource _cts = new();
    private readonly Dictionary<string, Ring> _history = [];
    private volatile SystemSnapshot? _latest;
    private volatile Computer? _lhm;
    private readonly object _lhmLock = new();

    private PdhQuery? _pdh;
    private PdhCounter? _cpuUtil, _cpuPerf, _cpuFreq, _procs, _threads, _handles;
    private PdhCounter? _committed, _commitLimit, _modified, _standbyCore, _standbyNormal, _standbyReserve, _freeZero, _poolPaged, _poolNonPaged;
    private PdhCounter? _diskIdle, _diskResp, _diskRead, _diskWrite, _netSent, _netRecv, _gpuEngine, _gpuDed, _gpuShared;
    private Dictionary<string, NetworkInterface> _nicByPdhName = [];
    private DateTime _nicRefreshed = DateTime.MinValue;
    private readonly Thread _lhmThread;
    private volatile TempReadings? _temps;
    private DateTime _tempsUpdated = DateTime.MinValue;
    private volatile int _requestedRate;
    private int _activeRate;

    /// <summary>
    /// 【行為】建立取樣器並當場查好快的靜態資訊；不啟動執行緒，要另外呼叫 Start。
    ///   samplesPerSecond 是初始取樣頻率，不在 SystemSnapshot.AllowedRates 裡時改用預設值。
    /// </summary>
    public SystemSampler(int samplesPerSecond = SystemSnapshot.DefaultRate)
    {
        Static = StaticInfo.Create();
        _requestedRate = _activeRate = SystemSnapshot.AllowedRates.Contains(samplesPerSecond) ? samplesPerSecond : SystemSnapshot.DefaultRate;
        _thread = new Thread(Run) { IsBackground = true, Name = "OSView sampler", Priority = ThreadPriority.AboveNormal };
        _lhmThread = new Thread(RunLhm) { IsBackground = true, Name = "OSView sensors" };
    }

    /// <summary>
    /// 【何時能呼叫】任何時候、任何執行緒。
    /// 【行為】讀取或設定取樣頻率（每秒次數）。設定後在下一次取樣前生效：已收集的歷史依時間換算成新頻率的筆數，
    ///   不清空、時間軸不變（每條永遠是 60 秒份）。讀到的是最近一次設定的值（可能還沒生效）。
    /// 【會 throw】值不在 SystemSnapshot.AllowedRates 裡時丟 ArgumentOutOfRangeException。
    /// </summary>
    public int SamplesPerSecond
    {
        get => _requestedRate;
        set
        {
            if (!SystemSnapshot.AllowedRates.Contains(value)) throw new ArgumentOutOfRangeException(nameof(value), value, "不支援的取樣頻率");
            _requestedRate = value;
        }
    }

    /// <summary>靜態資訊；細節欄位會在 Start 之後由背景補上。</summary>
    public StaticInfo Static { get; }

    /// <summary>最新一份快照；第一次取樣完成前是 null（啟動後一個取樣間隔）。</summary>
    public SystemSnapshot? Latest => _latest;

    /// <summary>
    /// 【事件】每發佈一份新快照就觸發一次，在取樣執行緒上同步呼叫；訂閱者要自己切回 UI 執行緒。
    ///   訂閱者丟出的例外會被接住並忽略，不影響下一次取樣。
    /// </summary>
    public event Action<SystemSnapshot>? Updated;

    /// <summary>
    /// 【何時能呼叫】建構之後、Dispose 之前，只能呼叫一次。
    /// 【行為】啟動取樣執行緒，並在背景開始載入 WMI 細節與 LibreHardwareMonitor。
    /// </summary>
    public void Start()
    {
        Task.Run(Static.LoadDetails);
        Task.Run(OpenLhm);
        _thread.Start();
        _lhmThread.Start();
    }

    /// <summary>
    /// 【行為】同步跑一次取樣並回傳快照，不經過背景執行緒；給 --dump 這類一次性模式用。
    ///   第一次呼叫會先暖機一個取樣間隔（速率計數器需要兩筆）。呼叫端要自己隔一個取樣間隔再叫，速率才準。
    /// </summary>
    public SystemSnapshot SampleOnce()
    {
        if (_pdh is null)
        {
            InitPdh();
            _pdh!.Collect();
            Thread.Sleep(1000 / _activeRate);
        }
        if ((DateTime.Now - _tempsUpdated).TotalMilliseconds >= 950) RefreshTemps();
        return Sample(DateTime.Now);
    }

    /// <summary>
    /// 【何時能呼叫】Start 之前就要呼叫才有用；給 --dump 模式用，讓它不用等背景工作。
    /// 【行為】同步載入 WMI 細節與 LibreHardwareMonitor。
    /// </summary>
    public void LoadEverythingNow()
    {
        Static.LoadDetails();
        OpenLhm();
    }

    /// <summary>【行為】停止取樣執行緒（最多等兩秒）並關閉 LHM 與 PDH；重複呼叫無害。</summary>
    public void Dispose()
    {
        _cts.Cancel();
        if (_thread.IsAlive) _thread.Join(2000);
        if (_lhmThread.IsAlive) _lhmThread.Join(2000);
        lock (_lhmLock)
        {
            _lhm?.Close();
            _lhm = null;
        }
        _pdh?.Dispose();
    }

    private void OpenLhm()
    {
        try
        {
            var c = new Computer { IsCpuEnabled = true, IsGpuEnabled = true };
            c.Open();
            lock (_lhmLock)
            {
                if (_cts.IsCancellationRequested) { c.Close(); return; }
                _lhm = c;
            }
        }
        catch
        {
            // LHM 失敗時溫度一律顯示「—」
        }
    }

    private void Run()
    {
        try
        {
            InitPdh();
            _pdh!.Collect();
        }
        catch
        {
            return;
        }
        var clock = Stopwatch.StartNew();
        var start = DateTime.Now;
        long next = 1000 / _activeRate;
        while (!_cts.IsCancellationRequested)
        {
            long wait = next - clock.ElapsedMilliseconds;
            if (wait > 0 && _cts.Token.WaitHandle.WaitOne((int)wait)) break;
            // 快照時間用排定的時刻而不是實際完成的時刻：取樣耗時有快有慢，用排定時刻畫面捲動才會等速
            var scheduled = start.AddMilliseconds(next);
            if (_requestedRate != _activeRate) ChangeRate(_requestedRate);
            int interval = 1000 / _activeRate;
            // 落後太多（例如休眠喚醒）就重新對齊，不要連續補跑
            next = Math.Max(next + interval, clock.ElapsedMilliseconds + interval / 2);
            try
            {
                var snap = Sample(scheduled);
                _latest = snap;
                try { Updated?.Invoke(snap); } catch { /* 訂閱者的錯不影響取樣 */ }
            }
            catch
            {
                // 單次取樣失敗就跳過這一次
            }
        }
    }

    private void ChangeRate(int rate)
    {
        // 歷史依時間換算到新頻率：新陣列第 j 格對應「距今 (新長度-1-j)/新頻率 秒」，在舊陣列上線性內插，
        // 這樣切換頻率時曲線不清空、時間軸也不會被拉伸
        int oldRate = _activeRate, oldLen = SystemSnapshot.HistoryLengthFor(oldRate), newLen = SystemSnapshot.HistoryLengthFor(rate);
        foreach (var key in _history.Keys.ToList())
        {
            float[] old = _history[key].ToArray();
            var resampled = new float[newLen];
            for (int j = 0; j < newLen; j++)
            {
                double pos = oldLen - 1 - (double)(newLen - 1 - j) / rate * oldRate;
                if (pos < 0) { resampled[j] = float.NaN; continue; }
                int i0 = (int)Math.Floor(pos), i1 = Math.Min(i0 + 1, oldLen - 1);
                float a = old[i0], b = old[i1], f = (float)(pos - i0);
                resampled[j] = float.IsNaN(a) ? b : float.IsNaN(b) ? a : a + (b - a) * f;
            }
            _history[key] = new Ring(resampled);
        }
        _activeRate = rate;
    }

    private void InitPdh()
    {
        _pdh = new PdhQuery();
        var q = _pdh;
        _cpuUtil = q.TryAdd(@"\Processor Information(*)\% Processor Utility");
        _cpuPerf = q.TryAdd(@"\Processor Information(_Total)\% Processor Performance");
        _cpuFreq = q.TryAdd(@"\Processor Information(*)\Processor Frequency");
        _procs = q.TryAdd(@"\System\Processes");
        _threads = q.TryAdd(@"\System\Threads");
        _handles = q.TryAdd(@"\Process(_Total)\Handle Count");
        _committed = q.TryAdd(@"\Memory\Committed Bytes");
        _commitLimit = q.TryAdd(@"\Memory\Commit Limit");
        _modified = q.TryAdd(@"\Memory\Modified Page List Bytes");
        _standbyCore = q.TryAdd(@"\Memory\Standby Cache Core Bytes");
        _standbyNormal = q.TryAdd(@"\Memory\Standby Cache Normal Priority Bytes");
        _standbyReserve = q.TryAdd(@"\Memory\Standby Cache Reserve Bytes");
        _freeZero = q.TryAdd(@"\Memory\Free & Zero Page List Bytes");
        _poolPaged = q.TryAdd(@"\Memory\Pool Paged Bytes");
        _poolNonPaged = q.TryAdd(@"\Memory\Pool Nonpaged Bytes");
        _diskIdle = q.TryAdd(@"\PhysicalDisk(*)\% Idle Time");
        _diskResp = q.TryAdd(@"\PhysicalDisk(*)\Avg. Disk sec/Transfer");
        _diskRead = q.TryAdd(@"\PhysicalDisk(*)\Disk Read Bytes/sec");
        _diskWrite = q.TryAdd(@"\PhysicalDisk(*)\Disk Write Bytes/sec");
        _netSent = q.TryAdd(@"\Network Interface(*)\Bytes Sent/sec");
        _netRecv = q.TryAdd(@"\Network Interface(*)\Bytes Received/sec");
        _gpuEngine = q.TryAdd(@"\GPU Engine(*)\Utilization Percentage");
        _gpuDed = q.TryAdd(@"\GPU Adapter Memory(*)\Dedicated Usage");
        _gpuShared = q.TryAdd(@"\GPU Adapter Memory(*)\Shared Usage");
    }

    private SystemSnapshot Sample(DateTime time)
    {
        _pdh!.Collect();
        var touched = new HashSet<string>();
        void Push(string key, float value)
        {
            if (!_history.TryGetValue(key, out var r)) _history[key] = r = new Ring(SystemSnapshot.HistoryLengthFor(_activeRate));
            r.Push(value);
            touched.Add(key);
        }

        var cpu = SampleCpu(Push);
        var mem = SampleMemory(Push);
        var disks = SampleDisks(Push);
        var nics = SampleNics(Push);
        var (gpus, npu) = SampleGpus(Push);

        // 這一次沒出現的指標補 NaN，讓曲線斷開而不是停在舊值
        foreach (var (key, ring) in _history)
            if (!touched.Contains(key)) ring.Push(float.NaN);

        return new SystemSnapshot
        {
            SamplesPerSecond = _activeRate,
            Time = time,
            Static = Static,
            Cpu = cpu,
            Memory = mem,
            Disks = disks,
            Nics = nics,
            Gpus = gpus,
            Npu = npu,
            History = _history.ToDictionary(kv => kv.Key, kv => kv.Value.ToArray()),
        };
    }

    private CpuSample SampleCpu(Action<string, float> push)
    {
        var topo = Static.Cpu;
        var perLp = new Dictionary<int, float>();
        float total = 0;
        foreach (var (inst, v) in _cpuUtil?.ReadArray(noCap100: true) ?? [])
        {
            float val = (float)Math.Clamp(v, 0, 100);
            if (inst == "_Total") { total = val; continue; }
            int comma = inst.IndexOf(',');
            if (comma < 0) continue;
            string lp = inst[(comma + 1)..];
            if (lp == "_Total") continue;
            if (int.TryParse(lp, out int idx)) perLp[idx] = val;
        }
        var perCore = new float[topo.Cores.Count];
        for (int i = 0; i < perCore.Length; i++)
        {
            var lps = topo.Cores[i].LogicalProcessors;
            perCore[i] = lps.Count == 0 ? 0 : lps.Average(lp => perLp.GetValueOrDefault(lp));
            push(HistoryKeys.CpuCore(i), perCore[i]);
        }
        push(HistoryKeys.CpuTotal, total);

        double totalFreq = 0, maxFreq = 0;
        foreach (var (inst, v) in _cpuFreq?.ReadArray() ?? [])
        {
            if (inst == "_Total") totalFreq = v;
            else if (!inst.EndsWith("_Total")) maxFreq = Math.Max(maxFreq, v);
        }
        if (maxFreq > 0) Static.BaseGHz = maxFreq / 1000.0;
        double perf = _cpuPerf?.ReadSingle(noCap100: true) ?? 100;
        double speed = totalFreq * perf / 100.0 / 1000.0;

        var (pkg, coreTemps) = ReadCpuTemps(topo);
        return new CpuSample(
            total, perCore, speed,
            (int)(_procs?.ReadSingle() ?? 0),
            (int)(_threads?.ReadSingle() ?? 0),
            (int)(_handles?.ReadSingle() ?? 0),
            TimeSpan.FromMilliseconds(NativeMethods.GetTickCount64()),
            pkg, coreTemps);
    }

    private MemorySample SampleMemory(Action<string, float> push)
    {
        var ms = new NativeMethods.MEMORYSTATUSEX { Length = (uint)System.Runtime.InteropServices.Marshal.SizeOf<NativeMethods.MEMORYSTATUSEX>() };
        NativeMethods.GlobalMemoryStatusEx(ref ms);
        long total = (long)ms.TotalPhys, avail = (long)ms.AvailPhys;
        long L(PdhCounter? c) => (long)(c?.ReadSingle() ?? 0);
        long modified = L(_modified);
        long standby = L(_standbyCore) + L(_standbyNormal) + L(_standbyReserve);
        var m = new MemorySample(
            total, Math.Max(0, total - avail - modified), avail,
            L(_committed), L(_commitLimit), standby + modified, modified, standby, L(_freeZero),
            L(_poolPaged), L(_poolNonPaged));
        push(HistoryKeys.MemoryPercent, m.Percent);
        return m;
    }

    private List<DiskSample> SampleDisks(Action<string, float> push)
    {
        static Dictionary<string, double> Map(PdhCounter? c) =>
            (c?.ReadArray(noCap100: true) ?? []).Where(i => i.Instance != "_Total").ToDictionary(i => i.Instance, i => i.Value);
        var idle = Map(_diskIdle);
        var resp = Map(_diskResp);
        var read = Map(_diskRead);
        var write = Map(_diskWrite);
        var list = new List<DiskSample>();
        foreach (var (inst, idleV) in idle)
        {
            int space = inst.IndexOf(' ');
            string head = space < 0 ? inst : inst[..space];
            if (!int.TryParse(head, out int index)) continue;
            string letters = space < 0 ? "" : inst[(space + 1)..].Trim();
            var d = new DiskSample(index, letters, (float)Math.Clamp(100 - idleV, 0, 100),
                resp.GetValueOrDefault(inst) * 1000, read.GetValueOrDefault(inst), write.GetValueOrDefault(inst));
            push(HistoryKeys.DiskActive(index), d.Active);
            push(HistoryKeys.DiskRead(index), (float)d.ReadBps);
            push(HistoryKeys.DiskWrite(index), (float)d.WriteBps);
            list.Add(d);
        }
        list.Sort((a, b) => a.Index.CompareTo(b.Index));
        return list;
    }

    private List<NicSample> SampleNics(Action<string, float> push)
    {
        if ((DateTime.Now - _nicRefreshed).TotalSeconds > 10) RefreshNics();
        var sent = (_netSent?.ReadArray() ?? []).ToDictionary(i => i.Instance, i => i.Value);
        var list = new List<NicSample>();
        foreach (var (inst, recv) in _netRecv?.ReadArray() ?? [])
        {
            if (!_nicByPdhName.TryGetValue(inst, out var nic)) continue;
            if (nic.OperationalStatus != OperationalStatus.Up) continue;
            var kind = nic.NetworkInterfaceType switch
            {
                NetworkInterfaceType.Wireless80211 => NicKind.WiFi,
                NetworkInterfaceType.Ethernet or NetworkInterfaceType.GigabitEthernet or NetworkInterfaceType.FastEthernetT => NicKind.Ethernet,
                _ => NicKind.Other,
            };
            string? v4 = null, v6 = null;
            try
            {
                foreach (var a in nic.GetIPProperties().UnicastAddresses)
                {
                    if (a.Address.AddressFamily == AddressFamily.InterNetwork) v4 ??= a.Address.ToString();
                    else if (a.Address.AddressFamily == AddressFamily.InterNetworkV6 && !a.Address.IsIPv6LinkLocal) v6 ??= a.Address.ToString();
                    else if (a.Address.AddressFamily == AddressFamily.InterNetworkV6) v6 ??= a.Address.ToString();
                }
            }
            catch { /* 介面卡剛好消失 */ }
            var s = new NicSample(inst, nic.Name, nic.Description, kind, sent.GetValueOrDefault(inst), recv, v4, v6);
            push(HistoryKeys.NicSend(inst), (float)s.SendBps);
            push(HistoryKeys.NicRecv(inst), (float)s.RecvBps);
            list.Add(s);
        }
        list.Sort((a, b) => a.Kind.CompareTo(b.Kind));
        return list;
    }

    private void RefreshNics()
    {
        _nicRefreshed = DateTime.Now;
        var map = new Dictionary<string, NetworkInterface>();
        foreach (var n in NetworkInterface.GetAllNetworkInterfaces())
        {
            // PDH 的 Network Interface 執行個體名稱是把描述裡的這幾個字元換掉
            string key = n.Description.Replace('(', '[').Replace(')', ']').Replace('#', '_').Replace('/', '_').Replace('\\', '_');
            map.TryAdd(key, n);
        }
        _nicByPdhName = map;
    }

    private (List<GpuSample>, NpuSample?) SampleGpus(Action<string, float> push)
    {
        // 先把每個行程的執行個體加總到（LUID, 引擎編號）
        var perEngine = new Dictionary<(string Luid, int Eng), (string Type, double Sum)>();
        foreach (var (inst, v) in _gpuEngine?.ReadArray(noCap100: true) ?? [])
        {
            if (!TryParseEngine(inst, out string luid, out int eng, out string type)) continue;
            var key = (luid, eng);
            perEngine[key] = perEngine.TryGetValue(key, out var cur) ? (cur.Type, cur.Sum + v) : (type, v);
        }
        static Dictionary<string, double> MemMap(PdhCounter? c)
        {
            var d = new Dictionary<string, double>();
            foreach (var (inst, v) in c?.ReadArray() ?? [])
            {
                int phys = inst.IndexOf("_phys", StringComparison.Ordinal);
                d[phys > 0 ? inst[..phys] : inst] = v;
            }
            return d;
        }
        var ded = MemMap(_gpuDed);
        var shared = MemMap(_gpuShared);

        // 每個 LUID：各引擎種類取最大值；整體使用率取所有引擎中的最大值
        var byLuid = perEngine
            .GroupBy(kv => kv.Key.Luid)
            .ToDictionary(
                g => g.Key,
                g => g.Where(kv => kv.Value.Type.Length > 0)
                      .GroupBy(kv => kv.Value.Type)
                      .ToDictionary(t => t.Key, t => (float)Math.Clamp(t.Max(kv => kv.Value.Sum), 0, 100)));

        var gpus = new List<GpuSample>();
        foreach (var info in Static.Gpus)
        {
            var types = byLuid.GetValueOrDefault(info.Luid) ?? [];
            float usage = types.Count == 0 ? 0 : types.Values.Max();
            var engines = EnginePreference.Where(types.ContainsKey).Take(4)
                .Select(t => new EngineSample(t, types[t])).ToList();
            foreach (var e in engines) push(HistoryKeys.GpuEngine(info.Index, e.Type), e.Usage);
            long d = (long)ded.GetValueOrDefault(info.Luid), s = (long)shared.GetValueOrDefault(info.Luid);
            push(HistoryKeys.GpuUsage(info.Index), usage);
            push(HistoryKeys.GpuDedicated(info.Index), d);
            push(HistoryKeys.GpuShared(info.Index), s);
            gpus.Add(new GpuSample(info.Index, info.Luid, info.Name, usage, engines, d, s, ReadGpuTemp(info.Name)));
        }

        NpuSample? npu = null;
        string? npuLuid = byLuid.Keys.Where(l => !Static.AllDxgiLuids.Contains(l)).OrderBy(l => l).FirstOrDefault();
        if (npuLuid is not null)
        {
            var types = byLuid[npuLuid];
            float usage = types.Count == 0 ? 0 : types.Values.Max();
            long s = (long)shared.GetValueOrDefault(npuLuid);
            push(HistoryKeys.NpuUsage, usage);
            push(HistoryKeys.NpuShared, s);
            npu = new NpuSample(npuLuid, Static.NpuName ?? "NPU", usage, s);
        }
        return (gpus, npu);
    }

    /// <summary>解析 pid_X_luid_0x..._0x..._phys_0_eng_N_engtype_T；不符合格式回傳 false。</summary>
    internal static bool TryParseEngine(string inst, out string luid, out int eng, out string type)
    {
        luid = type = "";
        eng = -1;
        int l = inst.IndexOf("luid_", StringComparison.Ordinal);
        int p = inst.IndexOf("_phys_", StringComparison.Ordinal);
        int e = inst.IndexOf("_eng_", StringComparison.Ordinal);
        int t = inst.IndexOf("_engtype_", StringComparison.Ordinal);
        if (l < 0 || p < l || e < p || t < e) return false;
        luid = inst[l..p];
        if (!int.TryParse(inst.AsSpan(e + 5, t - e - 5), out eng)) return false;
        type = inst[(t + 9)..];
        return true;
    }

    private void RunLhm()
    {
        // LHM 一次更新約 115 毫秒（本機實測），放在自己的執行緒，取樣執行緒只讀現成結果，不會被它拖慢
        while (!_cts.IsCancellationRequested)
        {
            try { RefreshTemps(); } catch { /* 下一秒再試 */ }
            if (_cts.Token.WaitHandle.WaitOne(1000)) break;
        }
    }

    private void RefreshTemps()
    {
        lock (_lhmLock)
        {
            var lhm = _lhm;
            if (lhm is null) return;
            foreach (var hw in lhm.Hardware)
            {
                try { hw.Update(); } catch { /* 單一硬體更新失敗不影響其他 */ }
            }
            _temps = ReadTemps(lhm, Static.Cpu);
        }
        _tempsUpdated = DateTime.Now;
    }

    private static TempReadings ReadTemps(Computer lhm, CpuTopology topo)
    {
        var temps = new float?[topo.Cores.Count];
        float? package = null;
        var cpu = lhm.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.Cpu);
        if (cpu is not null)
        {
            // LHM 以「P-Core #n」「E-Core #n」命名，n 依作業系統核心順序在同類型中遞增；舊架構則是「CPU Core #n」
            var pCores = topo.Cores.Where(c => c.IsPerformance).ToList();
            var eCores = topo.Cores.Where(c => !c.IsPerformance).ToList();
            foreach (var s in cpu.Sensors)
            {
                if (s.SensorType != SensorType.Temperature || s.Value is not float v || v <= 0 || v > 150) continue;
                string name = s.Name;
                if (name == "CPU Package") { package = v; continue; }
                if (name.Contains("Distance", StringComparison.Ordinal)) continue;
                int hash = name.LastIndexOf('#');
                if (hash < 0 || !int.TryParse(name.AsSpan(hash + 1), out int n) || n < 1) continue;
                CoreInfo? core = name.StartsWith("P-Core", StringComparison.Ordinal) ? pCores.ElementAtOrDefault(n - 1)
                    : name.StartsWith("E-Core", StringComparison.Ordinal) ? eCores.ElementAtOrDefault(n - 1)
                    : name.StartsWith("CPU Core", StringComparison.Ordinal) ? topo.Cores.ElementAtOrDefault(n - 1)
                    : null;
                if (core is not null) temps[core.Index] = v;
            }
            // LHM 不認得這顆 CPU 的封裝感測器時，退而用最熱的核心
            package ??= temps.Max();
        }

        var gpus = new Dictionary<string, float>(StringComparer.OrdinalIgnoreCase);
        foreach (var hw in lhm.Hardware)
        {
            if (hw.HardwareType is not (HardwareType.GpuNvidia or HardwareType.GpuAmd or HardwareType.GpuIntel)) continue;
            var s = hw.Sensors.FirstOrDefault(x => x.SensorType == SensorType.Temperature && x.Name == "GPU Core");
            if (s?.Value is float v && v > 0) gpus[hw.Name.Trim()] = v;
        }
        return new TempReadings(package, temps, gpus);
    }

    private (float? Package, float?[] Cores) ReadCpuTemps(CpuTopology topo)
    {
        var t = _temps;
        return t is null ? (null, new float?[topo.Cores.Count]) : (t.Package, t.Cores);
    }

    private float? ReadGpuTemp(string gpuName) =>
        _temps?.Gpus.TryGetValue(gpuName, out var v) == true ? v : null;

    // LHM 執行緒最近一次讀到的溫度；建好後不再修改，取樣執行緒直接讀
    private sealed record TempReadings(float? Package, float?[] Cores, Dictionary<string, float> Gpus);

    /// <summary>固定長度的環狀緩衝區；ToArray 依時間由舊到新排列，還沒填到的格子是 NaN。</summary>
    private sealed class Ring
    {
        private readonly float[] _data;
        private int _next;

        public Ring(int length)
        {
            _data = new float[length];
            Array.Fill(_data, float.NaN);
        }

        // 用一段已依時間排好（由舊到新）的資料建緩衝區，換頻率時用
        public Ring(float[] ordered) => _data = ordered;
        public void Push(float v)
        {
            _data[_next] = v;
            _next = (_next + 1) % _data.Length;
        }

        public float[] ToArray()
        {
            var a = new float[_data.Length];
            int tail = _data.Length - _next;
            Array.Copy(_data, _next, a, 0, tail);
            Array.Copy(_data, 0, a, tail, _next);
            return a;
        }
    }
}

#region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 探測結果（--probe）：本機 P-core 是邏輯處理器 0、1、10～13，不是 0～5；一律以 CpuTopology 的 EfficiencyClass 分組。
// 2026-12-10 LHM 0.9.6 只走 PawnIO 驅動讀 MSR（已無 WinRing0）；沒裝 PawnIO 或沒提權時 CPU 溫度感測器全是 null。
//   已在本機裝 PawnIO 2.2.0、提權驗證：P-Core/E-Core #n 的感測器順序與 CpuTopology 核心順序一致，各核與 CPU Package 都有值。
//   同一份探測裡 LHM 的 P 核時脈約 5.08 GHz，而這裡的「速度」算出 3.77 GHz，可見速度近似值在負載下偏低。
//   NVIDIA 溫度走 NvAPI，不需管理員也讀得到。
// 2026-12-10 NPU（Intel AI Boost）不在 DXGI 列舉裡，只以「GPU 計數器裡有、DXGI 沒有」的 LUID 辨認；
//   名稱另由 WMI 的 ComputeAccelerator 類別補。軟體轉譯器（Basic Render Driver）也會出現在計數器裡，所以比對用 AllDxgiLuids（含軟體）。
// 2026-12-10 速度＝_Total 的 Processor Frequency × % Processor Performance；本機 P 核基頻 4200、E 核 3300、_Total 3600。
//   工作管理員實際公式未公開，這是近似值；低負載時會比工作管理員顯示的低（未並排對照過）。
// 2026-12-10 取樣頻率可在執行中切換（Jesse 指定 30/20/10/5/2/1、預設 2）。演變：固定 60 秒 → 捲動與頻率成正比（固定點數）
//   → 最後定案：前進速度獨立成選項（30/20/10/5/4/2/1 倍、預設 10），與頻率脫鉤。所以歷史保留 60 秒份、換頻率時依時間內插，
//   畫面端用 SystemSnapshot.WithView 切出 60÷倍數 秒來畫。別再改回「固定點數」。
//   LHM 不跟頻率走，固定約每秒更新一次。30 次/秒時 33 毫秒內的使用率很跳，這是資料本身的性質。
// 2026-12-10 畫面每隔約一秒頓一下：原因是 LHM 更新（約 115 ms）原本在取樣執行緒上，那次快照晚到，曲線停住再跳一格。
//   修法：LHM 搬到自己的執行緒，快照 Time 改用排定時刻，Dashboard 固定晚一個間隔顯示。
//   實測背景快照比排定時刻晚 35 ms（平均）、70 ms（最大）；PDH Collect 本身約 22 ms。30 次/秒（間隔 33 ms）時偶爾仍可能超過一個間隔。
//   量法：訂 Updated 事件記 DateTime.Now - snap.Time，跑 150 筆。
// 2026-12-10 已驗證：PDH 萬用字元計數器（GPU Engine 以 PID 為執行個體）在查詢建立後啟動的行程，下一次 Collect 就會出現，
//   不必重建查詢。驗法：建查詢 → 另開一個會用 GPU 的行程 → 比較前後執行個體裡的 pid 集合。
#endregion
