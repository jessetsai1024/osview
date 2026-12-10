namespace OSView.Rendering;

/// <summary>
/// 【職責】把原始數值轉成畫面上的字樣（GB、Mbps、MB/s、運作時間），單位規則仿工作管理員。
/// </summary>
internal static class Format
{
    private const double GiB = 1024.0 * 1024 * 1024;

    /// <summary>【行為】位元組轉「21.1 GB」；小於 1 GB 時用 MB。</summary>
    public static string Bytes(long bytes) =>
        bytes >= GiB ? $"{bytes / GiB:0.0} GB" : $"{bytes / 1024.0 / 1024:0} MB";

    /// <summary>【行為】位元組轉 GB 數字（不帶單位），例如「21.1」。</summary>
    public static string Gb(long bytes) => $"{bytes / GiB:0.0}";

    /// <summary>【行為】位元組/秒轉網路速率（位元/秒）：「840 Kbps」「1.1 Mbps」「1.2 Gbps」。</summary>
    public static string Bits(double bytesPerSec)
    {
        double bps = bytesPerSec * 8;
        return bps >= 1e9 ? $"{bps / 1e9:0.0} Gbps"
            : bps >= 1e6 ? $"{bps / 1e6:0.0} Mbps"
            : $"{bps / 1e3:0} Kbps";
    }

    /// <summary>【行為】位元組/秒轉磁碟速率：「512 KB/s」「8.4 MB/s」。</summary>
    public static string Rate(double bytesPerSec) =>
        bytesPerSec >= 1024 * 1024 ? $"{bytesPerSec / 1024 / 1024:0.0} MB/s" : $"{bytesPerSec / 1024:0} KB/s";

    /// <summary>【行為】曲線涵蓋的時間轉短字串：未滿 2 分鐘寫「15 秒」「2.5 秒」「75 秒」，否則寫「2.5 分鐘」「5 分鐘」。</summary>
    public static string Window(double seconds) =>
        seconds < 120 ? $"{seconds:0.#} 秒" : $"{seconds / 60:0.#} 分鐘";

    /// <summary>【行為】運作時間轉「天:時:分:秒」，例如「0:01:13:02」，同工作管理員。</summary>
    public static string Uptime(TimeSpan t) => $"{(int)t.TotalDays}:{t.Hours:00}:{t.Minutes:00}:{t.Seconds:00}";

    /// <summary>【行為】溫度轉「52 °C」；null 時回傳「—」。</summary>
    public static string Temp(float? c) => c is float v ? $"{v:0} °C" : "—";

    /// <summary>
    /// 【行為】替速率圖挑一個好讀的上限：不小於 value，且是 1、2、5 乘以 10 的次方；最小 minimum。
    /// </summary>
    public static double NiceMax(double value, double minimum)
    {
        double v = Math.Max(value, minimum);
        double p = Math.Pow(10, Math.Floor(Math.Log10(v)));
        foreach (double m in new[] { 1.0, 2.0, 5.0, 10.0 })
            if (v <= m * p) return m * p;
        return 10 * p;
    }
}
