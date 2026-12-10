using System.IO;
using System.Management;
using System.Runtime.Intrinsics.X86;
using OSView.Native;
using Vortice.DXGI;

namespace OSView.Sampling;

/// <summary>
/// 【職責】程式執行期間不會變的硬體資訊：CPU 拓撲、記憶體安裝量、GPU 清單，以及從 WMI 慢慢查的細節
///   （記憶體速度與插槽、磁碟型號與容量、驅動程式版本）。
/// 【生命週期】SystemSampler 啟動時用 Create 建立（快的部分當場查好），再在背景呼叫 LoadDetails 補細節。
/// 【執行緒】細節欄位由背景執行緒寫一次、畫面執行緒讀；每個欄位都是整包不可變物件，以 volatile 參考替換，讀到的不是 null 就是完整的。
/// </summary>
internal sealed class StaticInfo
{
    private volatile MemoryDetails? _memory;
    private volatile IReadOnlyDictionary<int, DiskDetails>? _disks;
    private volatile IReadOnlyDictionary<string, DriverDetails>? _drivers;
    private volatile string? _npuName;

    /// <summary>CPU 拓撲。</summary>
    public required CpuTopology Cpu { get; init; }

    /// <summary>主機板上安裝的記憶體總量（位元組），含硬體保留；查不到時等於作業系統可用量。</summary>
    public required long InstalledMemory { get; init; }

    /// <summary>作業系統可用的實體記憶體總量（位元組）。</summary>
    public required long VisibleMemory { get; init; }

    /// <summary>GPU 介面卡（DXGI 列舉順序，已排除軟體轉譯器）。</summary>
    public required IReadOnlyList<GpuAdapterInfo> Gpus { get; init; }

    /// <summary>DXGI 列舉到的所有 LUID（含軟體轉譯器）；不在這裡面、卻出現在 GPU 計數器裡的 LUID 就是 NPU 這類運算加速器。</summary>
    public required IReadOnlySet<string> AllDxgiLuids { get; init; }

    /// <summary>虛擬化是否已啟用：韌體旗標或已有 Hypervisor 在跑（Hyper-V 執行時韌體旗標會回報 false）。</summary>
    public required bool VirtualizationEnabled { get; init; }

    /// <summary>CPU 基本速度（GHz）；第一次 PDH 取樣後才有值，之前是 0。</summary>
    public double BaseGHz { get; set; }

    /// <summary>記憶體細節；背景載入完成前是 null。</summary>
    public MemoryDetails? Memory => _memory;

    /// <summary>依磁碟編號查的磁碟細節；背景載入完成前是 null。</summary>
    public IReadOnlyDictionary<int, DiskDetails>? Disks => _disks;

    /// <summary>依裝置名稱（GPU、NPU）查的驅動程式細節；背景載入完成前是 null。</summary>
    public IReadOnlyDictionary<string, DriverDetails>? Drivers => _drivers;

    /// <summary>NPU 的裝置名稱（例如 Intel(R) AI Boost）；查不到或尚未載入時是 null。</summary>
    public string? NpuName => _npuName;

    /// <summary>
    /// NPU 可用的共用記憶體上限（位元組）。沿用系統回報給 GPU 的共用記憶體上限（同一套 WDDM 政策）；
    /// 沒有 GPU 可參考時用作業系統可用記憶體的一半。未與工作管理員的 NPU 頁對照驗證。
    /// </summary>
    public long NpuSharedLimit => Gpus.Count > 0 ? Gpus.Max(g => g.SharedTotal) : VisibleMemory / 2;

    /// <summary>
    /// 【行為】查好快的部分（拓撲、記憶體總量、DXGI 介面卡）並回傳；不碰 WMI，通常在 100 毫秒內完成。
    ///   DXGI 失敗時 GPU 清單為空，不丟例外。
    /// </summary>
    public static StaticInfo Create()
    {
        var ms = new NativeMethods.MEMORYSTATUSEX { Length = (uint)System.Runtime.InteropServices.Marshal.SizeOf<NativeMethods.MEMORYSTATUSEX>() };
        NativeMethods.GlobalMemoryStatusEx(ref ms);
        long installed = NativeMethods.GetPhysicallyInstalledSystemMemory(out ulong kb) ? (long)kb * 1024 : (long)ms.TotalPhys;
        var topo = CpuTopology.Detect();
        bool hypervisor = X86Base.IsSupported && (X86Base.CpuId(1, 0).Ecx & (1 << 31)) != 0;
        var allLuids = new HashSet<string>();
        return new StaticInfo
        {
            Cpu = topo,
            InstalledMemory = installed,
            VisibleMemory = (long)ms.TotalPhys,
            Gpus = EnumerateGpus(allLuids),
            AllDxgiLuids = allLuids,
            VirtualizationEnabled = topo.VirtualizationEnabled || hypervisor,
        };
    }

    /// <summary>
    /// 【何時能呼叫】Create 之後，建議在背景執行緒（WMI 查詢約需一到數秒）。
    /// 【行為】用 WMI 補記憶體、磁碟、驅動程式與 NPU 名稱；每一項各自失敗不影響其他項，失敗的項目維持 null。
    /// </summary>
    public void LoadDetails()
    {
        Try(() => _memory = QueryMemory());
        Try(() => _disks = QueryDisks());
        Try(() => _npuName = QueryNpuName());
        Try(() => _drivers = QueryDrivers());
    }

    private static List<GpuAdapterInfo> EnumerateGpus(HashSet<string> allLuids)
    {
        var list = new List<GpuAdapterInfo>();
        try
        {
            DXGI.CreateDXGIFactory1(out IDXGIFactory1? factory).CheckError();
            using (factory)
            {
                for (uint i = 0; factory!.EnumAdapters1(i, out IDXGIAdapter1? adapter).Success; i++)
                {
                    using (adapter)
                    {
                        var d = adapter!.Description1;
                        string luid = LuidKey(d.Luid.HighPart, d.Luid.LowPart);
                        allLuids.Add(luid);
                        if ((d.Flags & AdapterFlags.Software) != 0) continue;
                        // 同一張實體卡可能被列舉兩次（不同輸出），以 LUID 去重
                        if (list.Any(g => g.Luid == luid)) continue;
                        // PointerUSize 直接轉 long 會經過 uint，超過 4 GB 就溢位；一定要先轉 nuint
                        list.Add(new GpuAdapterInfo(list.Count, luid, d.Description.Trim(), (long)(nuint)d.DedicatedVideoMemory, (long)(nuint)d.SharedSystemMemory));
                    }
                }
            }
        }
        catch
        {
            // DXGI 不可用時當作沒有 GPU
        }
        return list;
    }

    /// <summary>把 LUID 轉成 PDH 執行個體名稱裡的寫法，例如 luid_0x00000000_0x000167E2。</summary>
    public static string LuidKey(int high, uint low) => $"luid_0x{high:X8}_0x{low:X8}";

    private MemoryDetails QueryMemory()
    {
        int? speed = null, slotsUsed = 0, slotsTotal = null;
        string? form = null, type = null;
        foreach (var o in Wmi(@"root\cimv2", "SELECT ConfiguredClockSpeed, Speed, FormFactor, SMBIOSMemoryType FROM Win32_PhysicalMemory"))
        {
            slotsUsed++;
            speed ??= ToInt(o["ConfiguredClockSpeed"]) is int c and > 0 ? c : ToInt(o["Speed"]);
            form ??= ToInt(o["FormFactor"]) switch { 8 => "DIMM", 12 => "SODIMM", _ => null };
            type ??= ToInt(o["SMBIOSMemoryType"]) switch { 26 => "DDR4", 34 => "DDR5", 35 => "LPDDR5", 30 => "LPDDR4", 24 => "DDR3", _ => null };
        }
        foreach (var o in Wmi(@"root\cimv2", "SELECT MemoryDevices FROM Win32_PhysicalMemoryArray"))
            slotsTotal = (slotsTotal ?? 0) + (ToInt(o["MemoryDevices"]) ?? 0);
        return new MemoryDetails(type, speed, slotsUsed, slotsTotal, form, Math.Max(0, InstalledMemory - VisibleMemory));
    }

    private static Dictionary<int, DiskDetails> QueryDisks()
    {
        const string storage = @"root\Microsoft\Windows\Storage";
        var letters = new Dictionary<int, List<char>>();
        foreach (var o in Wmi(storage, "SELECT DiskNumber, DriveLetter FROM MSFT_Partition"))
        {
            int disk = ToInt(o["DiskNumber"]) ?? -1;
            char letter = o["DriveLetter"] is char ch ? ch : (char)(ToInt(o["DriveLetter"]) ?? 0);
            if (disk < 0 || !char.IsLetter(letter)) continue;
            if (!letters.TryGetValue(disk, out var l)) letters[disk] = l = [];
            l.Add(char.ToUpperInvariant(letter));
        }
        var pageFileLetters = Wmi(@"root\cimv2", "SELECT Name FROM Win32_PageFileUsage")
            .Select(o => (o["Name"] as string ?? "").FirstOrDefault())
            .Where(char.IsLetter).Select(char.ToUpperInvariant).ToHashSet();
        char systemLetter = char.ToUpperInvariant(Path.GetPathRoot(Environment.SystemDirectory)?.FirstOrDefault() ?? 'C');

        var result = new Dictionary<int, DiskDetails>();
        foreach (var o in Wmi(storage, "SELECT DeviceId, FriendlyName, MediaType, BusType, Size FROM MSFT_PhysicalDisk"))
        {
            int index = int.TryParse(o["DeviceId"]?.ToString(), out int id) ? id : -1;
            if (index < 0) continue;
            int media = ToInt(o["MediaType"]) ?? 0;
            int bus = ToInt(o["BusType"]) ?? 0;
            string kind = media switch { 4 => "SSD", 3 => "HDD", _ => "磁碟" };
            if (bus == 17) kind += " (NVMe)";
            else if (bus == 7) kind += " (USB)";
            var myLetters = letters.TryGetValue(index, out var ls) ? ls : [];
            long formatted = 0;
            foreach (char c in myLetters)
            {
                try { var di = new DriveInfo(c + ":\\"); if (di.IsReady) formatted += di.TotalSize; }
                catch { /* 無法讀的磁碟區略過 */ }
            }
            result[index] = new DiskDetails(
                index,
                (o["FriendlyName"] as string)?.Trim(),
                ToLong(o["Size"]),
                kind,
                formatted > 0 ? formatted : null,
                myLetters.Contains(systemLetter),
                myLetters.Any(pageFileLetters.Contains));
        }
        return result;
    }

    private static string? QueryNpuName() =>
        Wmi(@"root\cimv2", "SELECT Name FROM Win32_PnPEntity WHERE PNPClass = 'ComputeAccelerator'")
            .Select(o => o["Name"] as string).FirstOrDefault(n => !string.IsNullOrWhiteSpace(n));

    private static Dictionary<string, DriverDetails> QueryDrivers()
    {
        var result = new Dictionary<string, DriverDetails>(StringComparer.OrdinalIgnoreCase);
        foreach (var o in Wmi(@"root\cimv2", "SELECT DeviceName, DeviceID, DriverVersion, DriverDate FROM Win32_PnPSignedDriver WHERE DeviceClass = 'DISPLAY' OR DeviceClass = 'COMPUTEACCELERATOR'"))
        {
            string? name = (o["DeviceName"] as string)?.Trim();
            if (string.IsNullOrEmpty(name)) continue;
            DateTime? date = o["DriverDate"] is string s && s.Length >= 8
                ? DateTime.TryParseExact(s[..8], "yyyyMMdd", null, System.Globalization.DateTimeStyles.None, out var d) ? d : null
                : null;
            result[name] = new DriverDetails(o["DriverVersion"] as string, date, QueryLocation(o["DeviceID"] as string));
        }
        return result;
    }

    private static string? QueryLocation(string? deviceId)
    {
        if (string.IsNullOrEmpty(deviceId)) return null;
        try
        {
            string escaped = deviceId.Replace("\\", "\\\\").Replace("'", "\\'");
            using var searcher = new ManagementObjectSearcher(@"root\cimv2", $"SELECT * FROM Win32_PnPEntity WHERE DeviceID = '{escaped}'");
            foreach (ManagementObject entity in searcher.Get())
            {
                using (entity)
                {
                    var inParams = entity.GetMethodParameters("GetDeviceProperties");
                    inParams["devicePropertyKeys"] = new[] { "DEVPKEY_Device_LocationInfo" };
                    var outParams = entity.InvokeMethod("GetDeviceProperties", inParams, null);
                    if (outParams?["deviceProperties"] is ManagementBaseObject[] props)
                        foreach (var p in props)
                            if (p["Data"] is string loc && !string.IsNullOrWhiteSpace(loc)) return loc;
                }
            }
        }
        catch
        {
            // 位置資訊只是錦上添花，查不到就算了
        }
        return null;
    }

    private static List<ManagementBaseObject> Wmi(string scope, string query)
    {
        using var searcher = new ManagementObjectSearcher(scope, query);
        return searcher.Get().Cast<ManagementBaseObject>().ToList();
    }

    private static int? ToInt(object? v) => v is null ? null : int.TryParse(v.ToString(), out int i) ? i : null;

    private static long? ToLong(object? v) => v is null ? null : long.TryParse(v.ToString(), out long l) ? l : null;

    private static void Try(Action a)
    {
        try { a(); }
        catch { /* 單項失敗維持 null */ }
    }
}

/// <summary>DXGI 列舉到的一張 GPU：Index 是顯示用編號（GPU 0、GPU 1），記憶體上限單位是位元組。</summary>
internal sealed record GpuAdapterInfo(int Index, string Luid, string Name, long DedicatedTotal, long SharedTotal);

/// <summary>記憶體細節：種類（DDR5 等）、速度（MT/s）、已用與總插槽數、外型規格、硬體保留量（位元組）；查不到的欄位是 null。</summary>
internal sealed record MemoryDetails(string? Type, int? SpeedMTs, int? SlotsUsed, int? SlotsTotal, string? FormFactor, long HardwareReserved);

/// <summary>磁碟細節：型號、原始容量、類型字樣（例如「SSD (NVMe)」）、已格式化容量、是否為系統磁碟、是否有分頁檔。</summary>
internal sealed record DiskDetails(int Index, string? Model, long? Size, string Type, long? Formatted, bool IsSystem, bool HasPageFile);

/// <summary>驅動程式版本、日期與實體位置字樣（作業系統語系的原文，例如「PCI 匯流排 1、裝置 0、功能 0」）。</summary>
internal sealed record DriverDetails(string? Version, DateTime? Date, string? Location);
