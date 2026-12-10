using System.IO;
using System.Management;
using System.Net.NetworkInformation;
using System.Text;
using LibreHardwareMonitor.Hardware;
using OSView.Native;
using OSView.Sampling;
using Vortice.DXGI;

namespace OSView.Diagnostics;

/// <summary>
/// 【職責】把這台電腦上每一個資料來源的原始讀值傾印成文字檔，用來在寫正式取樣程式前確認名稱、單位與對應關係。
///   不負責任何畫面；由 OSView.exe --probe 觸發。
/// 【設計備註】每一段各自 try/catch，任何一個來源失敗只記下錯誤、不影響其他段落。
/// </summary>
internal static class Probe
{
    /// <summary>
    /// 【行為】收集所有來源的原始資料（約需 2 秒，因為速率計數器要取兩次樣），寫到 outputPath（UTF-8）。
    ///   檔案已存在時覆寫。
    /// </summary>
    public static void Run(string outputPath)
    {
        var sb = new StringBuilder();
        Section(sb, "環境", () =>
        {
            sb.AppendLine($"時間 {DateTime.Now:yyyy-MM-dd HH:mm:ss}");
            sb.AppendLine($"管理員 {new System.Security.Principal.WindowsPrincipal(System.Security.Principal.WindowsIdentity.GetCurrent()).IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator)}");
            sb.AppendLine($"OS {Environment.OSVersion}");
        });
        Section(sb, "CPU 拓撲", () =>
        {
            var t = CpuTopology.Detect();
            sb.AppendLine($"名稱 {t.Name}；插槽 {t.Sockets}；核心 {t.Cores.Count}（P {t.PerformanceCoreCount} / E {t.EfficientCoreCount}）；邏輯 {t.LogicalProcessors}；虛擬化 {t.VirtualizationEnabled}");
            sb.AppendLine($"快取 L1 {t.CacheBytesByLevel[0]}、L2 {t.CacheBytesByLevel[1]}、L3 {t.CacheBytesByLevel[2]}");
            foreach (var c in t.Cores)
                sb.AppendLine($"  core {c.Index}: eff={c.EfficiencyClass} P={c.IsPerformance} LP=[{string.Join(",", c.LogicalProcessors)}]");
        });
        Section(sb, "PDH", () => ProbePdh(sb));
        Section(sb, "DXGI 介面卡", () =>
        {
            DXGI.CreateDXGIFactory1(out IDXGIFactory1? factory).CheckError();
            using (factory)
            {
                for (uint i = 0; factory!.EnumAdapters1(i, out IDXGIAdapter1? adapter).Success; i++)
                {
                    using (adapter)
                    {
                        var d = adapter!.Description1;
                        sb.AppendLine($"  [{i}] {d.Description} luid=0x{d.Luid.HighPart:X8}_0x{d.Luid.LowPart:X8} dedicated={d.DedicatedVideoMemory} shared={d.SharedSystemMemory} flags={d.Flags} vendor=0x{d.VendorId:X4}");
                    }
                }
            }
        });
        Section(sb, "網路介面卡", () =>
        {
            foreach (var n in NetworkInterface.GetAllNetworkInterfaces())
            {
                var ips = n.GetIPProperties().UnicastAddresses.Select(a => a.Address.ToString());
                sb.AppendLine($"  {n.Name} | {n.Description} | {n.NetworkInterfaceType} | {n.OperationalStatus} | {n.Speed} | {string.Join(" ", ips)}");
            }
        });
        Section(sb, "WMI", () =>
        {
            Wmi(sb, @"root\cimv2", "SELECT Capacity, ConfiguredClockSpeed, Speed, FormFactor, SMBIOSMemoryType, DeviceLocator FROM Win32_PhysicalMemory");
            Wmi(sb, @"root\cimv2", "SELECT MemoryDevices FROM Win32_PhysicalMemoryArray");
            Wmi(sb, @"root\Microsoft\Windows\Storage", "SELECT DeviceId, FriendlyName, MediaType, BusType, Size FROM MSFT_PhysicalDisk");
            Wmi(sb, @"root\cimv2", "SELECT Name, DriverVersion, DriverDate, PNPDeviceID FROM Win32_VideoController");
            Wmi(sb, @"root\cimv2", "SELECT Name, PNPClass, PNPDeviceID FROM Win32_PnPEntity WHERE PNPClass = 'ComputeAccelerator'");
            Wmi(sb, @"root\cimv2", "SELECT Name FROM Win32_PageFileUsage");
        });
        Section(sb, "LibreHardwareMonitor", () =>
        {
            var computer = new Computer { IsCpuEnabled = true, IsGpuEnabled = true };
            computer.Open();
            try
            {
                foreach (var hw in computer.Hardware)
                {
                    hw.Update();
                    sb.AppendLine($"  {hw.HardwareType} | {hw.Name}");
                    foreach (var s in hw.Sensors)
                        sb.AppendLine($"    {s.SensorType,-12} idx={s.Index,-3} {s.Name} = {(s.Value is float v ? v.ToString("0.###") : "null")}");
                }
            }
            finally
            {
                computer.Close();
            }
        });
        File.WriteAllText(outputPath, sb.ToString(), new UTF8Encoding(true));
    }

    private static void ProbePdh(StringBuilder sb)
    {
        using var q = new PdhQuery();
        string[] paths =
        [
            @"\Processor Information(*)\% Processor Utility",
            @"\Processor Information(*)\% Processor Performance",
            @"\Processor Information(*)\Processor Frequency",
            @"\System\Processes",
            @"\System\Threads",
            @"\Process(_Total)\Handle Count",
            @"\Memory\Committed Bytes",
            @"\Memory\Commit Limit",
            @"\Memory\Modified Page List Bytes",
            @"\Memory\Standby Cache Core Bytes",
            @"\Memory\Standby Cache Normal Priority Bytes",
            @"\Memory\Standby Cache Reserve Bytes",
            @"\Memory\Free & Zero Page List Bytes",
            @"\Memory\Pool Paged Bytes",
            @"\Memory\Pool Nonpaged Bytes",
            @"\PhysicalDisk(*)\% Idle Time",
            @"\PhysicalDisk(*)\Avg. Disk sec/Transfer",
            @"\PhysicalDisk(*)\Disk Read Bytes/sec",
            @"\PhysicalDisk(*)\Disk Write Bytes/sec",
            @"\Network Interface(*)\Bytes Sent/sec",
            @"\Network Interface(*)\Bytes Received/sec",
            @"\GPU Engine(*)\Utilization Percentage",
            @"\GPU Adapter Memory(*)\Dedicated Usage",
            @"\GPU Adapter Memory(*)\Shared Usage",
        ];
        var counters = paths.Select(p => (p, c: q.TryAdd(p))).ToList();
        q.Collect();
        Thread.Sleep(1000);
        q.Collect();
        foreach (var (p, c) in counters)
        {
            if (c is null) { sb.AppendLine($"  {p}: <無法加入>"); continue; }
            var items = c.ReadArray(noCap100: true);
            if (p.StartsWith(@"\GPU Engine"))
            {
                // 每個行程一個執行個體，太多；改成依 luid + 引擎彙總
                var agg = items
                    .Select(i => (key: GpuKey(i.Instance), i.Value))
                    .GroupBy(x => x.key)
                    .Select(g => $"{g.Key} = {g.Sum(x => x.Value):0.##}")
                    .OrderBy(s => s);
                sb.AppendLine($"  {p}: {items.Count} 個執行個體，彙總：");
                foreach (var s in agg) sb.AppendLine($"    {s}");
                continue;
            }
            sb.AppendLine($"  {p}:");
            foreach (var (inst, v) in items) sb.AppendLine($"    [{inst}] = {v:0.###}");
        }
    }

    private static string GpuKey(string instance)
    {
        int luid = instance.IndexOf("luid_", StringComparison.Ordinal);
        return luid >= 0 ? instance[luid..] : instance;
    }

    private static void Wmi(StringBuilder sb, string scope, string query)
    {
        sb.AppendLine($"  {query}");
        try
        {
            using var searcher = new ManagementObjectSearcher(scope, query);
            foreach (ManagementBaseObject o in searcher.Get())
                sb.AppendLine("    " + string.Join(" | ", o.Properties.Cast<PropertyData>().Select(p => $"{p.Name}={p.Value}")));
        }
        catch (Exception ex)
        {
            sb.AppendLine($"    錯誤：{ex.Message}");
        }
    }

    private static void Section(StringBuilder sb, string title, Action body)
    {
        sb.AppendLine($"== {title} ==");
        try { body(); }
        catch (Exception ex) { sb.AppendLine($"  錯誤：{ex.GetType().Name}: {ex.Message}"); }
        sb.AppendLine();
    }
}
