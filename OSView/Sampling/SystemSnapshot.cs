namespace OSView.Sampling;

/// <summary>
/// 【職責】某一次取樣的完整系統狀態，加上到這一次為止的歷史曲線；畫面只讀它，不碰任何資料來源。
/// 【生命週期】由 SystemSampler 每次取樣建一份新的並發佈；建好後不再修改，可以跨執行緒共用。
/// 【設計備註】歷史放在 History 字典裡，鍵見 HistoryKeys；取樣端給的每條長度是 HistoryLengthFor(SamplesPerSecond)，
///   也就是最長時間窗（MaxWindowSeconds）份的取樣；索引 0 最舊、最後一格是這一次；還沒取到的舊格是 NaN。
///   畫面依曲線前進速度用 WithView 切出最後一段再畫，所以捲動速度只由前進速度決定、與取樣頻率無關。
/// </summary>
internal sealed class SystemSnapshot
{
    /// <summary>可選的取樣頻率（每秒次數），由快到慢；設定畫面依這個順序列出。</summary>
    public static readonly int[] AllowedRates = [30, 20, 10, 5, 2, 1];

    /// <summary>預設取樣頻率（每秒次數）。</summary>
    public const int DefaultRate = 2;

    /// <summary>可選的曲線前進速度（倍數），由快到慢；1 倍時曲線涵蓋 60 秒，n 倍時涵蓋 60 ÷ n 秒。</summary>
    public static readonly int[] AllowedSpeeds = [30, 20, 10, 5, 4, 2, 1];

    /// <summary>預設曲線前進速度（倍數）。</summary>
    public const int DefaultSpeed = 10;

    /// <summary>1 倍速時曲線涵蓋的時間（秒），也是取樣端保留的最長歷史。</summary>
    public const int MaxWindowSeconds = 60;

    /// <summary>
    /// 【行為】某個取樣頻率下取樣端每條歷史的長度（筆數）：MaxWindowSeconds 秒份的取樣再多兩格，
    ///   讓平滑捲動時左邊緣不會露白。
    /// </summary>
    public static int HistoryLengthFor(int samplesPerSecond) => MaxWindowSeconds * samplesPerSecond + 2;

    /// <summary>【行為】某個前進速度下曲線涵蓋的時間（秒）：60 ÷ 倍數，例如 4 倍是 15 秒。</summary>
    public static double WindowSecondsFor(int speed) => (double)MaxWindowSeconds / speed;

    /// <summary>
    /// 曲線涵蓋的時間（秒）；畫面標籤「過去 N 秒」用它。取樣端給的快照是 MaxWindowSeconds，
    /// 經過 WithView 切過的快照是切的那一段。
    /// </summary>
    public double WindowSeconds { get; init; } = MaxWindowSeconds;

    /// <summary>
    /// 【行為】回傳一份複本，History 每條只留最後 windowSeconds 秒份的取樣再多兩格（不足的話整條保留），
    ///   WindowSeconds 設成 windowSeconds；其餘欄位相同。給畫面依前進速度切曲線用。
    /// </summary>
    public SystemSnapshot WithView(double windowSeconds)
    {
        int keep = (int)Math.Round(windowSeconds * SamplesPerSecond) + 2;
        var history = History.ToDictionary(kv => kv.Key, kv => kv.Value.Length <= keep ? kv.Value : kv.Value[^keep..]);
        return new SystemSnapshot
        {
            WindowSeconds = windowSeconds,
            SamplesPerSecond = SamplesPerSecond,
            Time = Time,
            Static = Static,
            Cpu = Cpu,
            Memory = Memory,
            Disks = Disks,
            Nics = Nics,
            Gpus = Gpus,
            Npu = Npu,
            History = history,
        };
    }

    /// <summary>這份快照產生時的取樣頻率（每秒次數）；畫面用它換算平滑捲動的位移。</summary>
    public required int SamplesPerSecond { get; init; }

    /// <summary>
    /// 這份快照排定的取樣時刻（本機時間）；背景取樣時相鄰兩份恰好差一個取樣間隔，實際資料可能晚幾十毫秒才發佈。
    /// 畫面用它算平滑捲動的位移。--dump 這類同步取樣時是實際取樣時刻。
    /// </summary>
    public required DateTime Time { get; init; }

    /// <summary>靜態資訊（型號、容量、驅動程式版本等）；部分欄位由背景載入，載入完成前是 null。</summary>
    public required StaticInfo Static { get; init; }

    /// <summary>CPU 這一次取樣的狀態。</summary>
    public required CpuSample Cpu { get; init; }

    /// <summary>記憶體這一次取樣的狀態。</summary>
    public required MemorySample Memory { get; init; }

    /// <summary>實體磁碟，依編號排序。</summary>
    public required IReadOnlyList<DiskSample> Disks { get; init; }

    /// <summary>已連線的實體網路介面卡。</summary>
    public required IReadOnlyList<NicSample> Nics { get; init; }

    /// <summary>GPU，依 DXGI 列舉順序（與工作管理員的 GPU 0、GPU 1 編號一致），不含軟體轉譯器。</summary>
    public required IReadOnlyList<GpuSample> Gpus { get; init; }

    /// <summary>NPU；這台電腦沒有或偵測不到時是 null。</summary>
    public required NpuSample? Npu { get; init; }

    /// <summary>各項指標的歷史曲線，鍵見 HistoryKeys。查不到的鍵代表該指標不存在。</summary>
    public required IReadOnlyDictionary<string, float[]> History { get; init; }

    /// <summary>【行為】取一條歷史曲線；不存在時回傳 null。</summary>
    public float[]? GetHistory(string key) => History.TryGetValue(key, out var h) ? h : null;
}

/// <summary>歷史曲線的鍵名產生器；取樣端與畫面端共用，避免兩邊各自拼字串對不上。</summary>
internal static class HistoryKeys
{
    /// <summary>CPU 整體使用率（%）。</summary>
    public const string CpuTotal = "cpu.total";
    /// <summary>記憶體使用率（%）。</summary>
    public const string MemoryPercent = "mem.pct";
    /// <summary>NPU 使用率（%）。</summary>
    public const string NpuUsage = "npu.usage";
    /// <summary>NPU 共用記憶體使用量（位元組）。</summary>
    public const string NpuShared = "npu.shared";

    /// <summary>某顆核心（依 CpuTopology 的核心編號）的使用率（%）。</summary>
    public static string CpuCore(int core) => $"cpu.core.{core}";
    /// <summary>某顆磁碟的使用中時間（%）。</summary>
    public static string DiskActive(int disk) => $"disk.{disk}.active";
    /// <summary>某顆磁碟的讀取速率（位元組/秒）。</summary>
    public static string DiskRead(int disk) => $"disk.{disk}.read";
    /// <summary>某顆磁碟的寫入速率（位元組/秒）。</summary>
    public static string DiskWrite(int disk) => $"disk.{disk}.write";
    /// <summary>某張網卡的傳送速率（位元組/秒）。</summary>
    public static string NicSend(string key) => $"net.{key}.send";
    /// <summary>某張網卡的接收速率（位元組/秒）。</summary>
    public static string NicRecv(string key) => $"net.{key}.recv";
    /// <summary>某張 GPU 的整體使用率（%）。</summary>
    public static string GpuUsage(int gpu) => $"gpu.{gpu}.usage";
    /// <summary>某張 GPU 某種引擎的使用率（%）。</summary>
    public static string GpuEngine(int gpu, string type) => $"gpu.{gpu}.eng.{type}";
    /// <summary>某張 GPU 的專用記憶體使用量（位元組）。</summary>
    public static string GpuDedicated(int gpu) => $"gpu.{gpu}.ded";
    /// <summary>某張 GPU 的共用記憶體使用量（位元組）。</summary>
    public static string GpuShared(int gpu) => $"gpu.{gpu}.shared";
}

/// <summary>
/// CPU 一次取樣的狀態（使用率是上次取樣以來的平均）。PerCore 與 CoreTemps 以 CpuTopology 的核心編號為索引；
/// 溫度每秒才更新一次，中間幾次沿用上一筆；讀不到（沒有管理員權限或沒裝 PawnIO）時是 null，不會是 0。
/// </summary>
internal sealed record CpuSample(
    float Total,
    float[] PerCore,
    double SpeedGHz,
    int Processes,
    int Threads,
    int Handles,
    TimeSpan Uptime,
    float? PackageTemp,
    float?[] CoreTemps);

/// <summary>
/// 記憶體一秒的狀態（位元組）。InUse 依工作管理員的定義：總量扣掉可用與已修改；
/// Cached 是待命加已修改。
/// </summary>
internal sealed record MemorySample(
    long Total,
    long InUse,
    long Available,
    long Committed,
    long CommitLimit,
    long Cached,
    long Modified,
    long Standby,
    long Free,
    long PagedPool,
    long NonPagedPool)
{
    /// <summary>使用率（%），定義同工作管理員：（總量 − 可用）÷ 總量。</summary>
    public float Percent => Total <= 0 ? 0 : (float)(100.0 * (Total - Available) / Total);
}

/// <summary>一顆實體磁碟一秒的狀態。Letters 例如「C: D:」；速率單位是位元組/秒。</summary>
internal sealed record DiskSample(int Index, string Letters, float Active, double AvgResponseMs, double ReadBps, double WriteBps);

/// <summary>網路介面卡種類，決定側欄顯示「乙太網路」還是「Wi-Fi」。</summary>
internal enum NicKind
{
    /// <summary>有線乙太網路。</summary>
    Ethernet,
    /// <summary>無線網路。</summary>
    WiFi,
    /// <summary>其他種類。</summary>
    Other,
}

/// <summary>
/// 一張網路介面卡一秒的狀態。Key 是 PDH 的執行個體名稱（同一張卡跨秒不變，用來接歷史曲線）；
/// 速率單位是位元組/秒；IPv4、IPv6 沒有時是 null。
/// </summary>
internal sealed record NicSample(string Key, string Name, string Description, NicKind Kind, double SendBps, double RecvBps, string? IPv4, string? IPv6);

/// <summary>
/// 一張 GPU 一次取樣的狀態。Usage 是所有引擎中最忙的那個（同工作管理員）；Engines 是畫面要顯示的四種引擎，
/// 依偏好順序排好；記憶體單位是位元組；Temp 每秒才更新一次，讀不到時是 null。
/// </summary>
internal sealed record GpuSample(int Index, string Luid, string Name, float Usage, IReadOnlyList<EngineSample> Engines, long DedicatedUsed, long SharedUsed, float? Temp);

/// <summary>GPU 的一種引擎（例如 3D、Copy）在這一秒的使用率（%）。Type 是 PDH 的原始引擎種類名稱。</summary>
internal sealed record EngineSample(string Type, float Usage);

/// <summary>NPU 一秒的狀態：使用率（%）與共用記憶體使用量（位元組）。</summary>
internal sealed record NpuSample(string Luid, string Name, float Usage, long SharedUsed);
