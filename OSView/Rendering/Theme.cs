using SkiaSharp;

namespace OSView.Rendering;

/// <summary>
/// 【職責】核准過的 mockup（CPU 頁）的配色與字型，所有頁面共用；改外觀只改這裡。
/// 【生命週期】靜態，第一次使用時載入字型，之後整個程式共用同一份 SKTypeface。
/// 【設計備註】SkiaSharp 4 的 DrawText 不做字型後援，所以分成兩種字：含中文的標籤一律用 UiFace（微軟正黑體 UI），
///   純數字用 MonoFace（Cascadia Mono，沒有時退到 Consolas）。混了中文的字串不要用 MonoFace。
/// </summary>
internal static class Theme
{
    /// <summary>視窗底色。</summary>
    public static readonly SKColor Background = SKColor.Parse("#0b0f17");
    /// <summary>主要文字。</summary>
    public static readonly SKColor Text = SKColor.Parse("#e6edf3");
    /// <summary>大標與側欄名稱。</summary>
    public static readonly SKColor TextStrong = SKColor.Parse("#f0f4f8");
    /// <summary>次要文字（欄位名稱、說明）。</summary>
    public static readonly SKColor TextDim = SKColor.Parse("#9aa4b2");
    /// <summary>介於主次之間的文字（副標、數值）。</summary>
    public static readonly SKColor TextSoft = SKColor.Parse("#c9d3de");
    /// <summary>圖表卡片底色；不透明，卡片外光暈才不會從內側透出來。</summary>
    public static readonly SKColor CardFill = new(9, 12, 19, 255);

    /// <summary>效能核心（P-core）主色，也是 CPU 的代表色。</summary>
    public static readonly SKColor PCore = SKColor.Parse("#3fd0ff");
    /// <summary>節能核心（E-core）主色。</summary>
    public static readonly SKColor ECore = SKColor.Parse("#ffb347");
    /// <summary>記憶體代表色。</summary>
    public static readonly SKColor Memory = SKColor.Parse("#b48cff");
    /// <summary>磁碟代表色（讀取也用這個）。</summary>
    public static readonly SKColor Disk = SKColor.Parse("#7ee787");
    /// <summary>磁碟寫入。</summary>
    public static readonly SKColor DiskWrite = SKColor.Parse("#ffb347");
    /// <summary>網路代表色（接收也用這個）。</summary>
    public static readonly SKColor Network = SKColor.Parse("#ff7eb6");
    /// <summary>網路傳送。</summary>
    public static readonly SKColor NetworkSend = SKColor.Parse("#ffd36b");
    /// <summary>NPU 代表色。</summary>
    public static readonly SKColor Npu = SKColor.Parse("#5cf2c4");
    /// <summary>警告（溫度偏高）。</summary>
    public static readonly SKColor Warn = SKColor.Parse("#ffb347");
    /// <summary>危險（溫度過高）。</summary>
    public static readonly SKColor Danger = SKColor.Parse("#ff5f4d");

    /// <summary>側欄寬度（DIP）。</summary>
    public const float SidebarWidth = 268;

    /// <summary>含中文的介面文字字型（一般粗細）。</summary>
    public static readonly SKTypeface UiFace = Load(["Microsoft JhengHei UI", "Microsoft JhengHei", "Segoe UI"], SKFontStyleWeight.Normal);
    /// <summary>含中文的介面文字字型（粗體）。</summary>
    public static readonly SKTypeface UiBold = Load(["Microsoft JhengHei UI", "Microsoft JhengHei", "Segoe UI"], SKFontStyleWeight.Bold);
    /// <summary>數字用的等寬字型。</summary>
    public static readonly SKTypeface MonoFace = Load(["Cascadia Mono", "Consolas"], SKFontStyleWeight.Normal);
    /// <summary>數字用的等寬字型（半粗）。</summary>
    public static readonly SKTypeface MonoBold = Load(["Cascadia Mono", "Consolas"], SKFontStyleWeight.SemiBold);

    /// <summary>
    /// 【行為】依廠商挑 GPU 的代表色：NVIDIA 綠、AMD 紅、其他（Intel 等）藍。
    /// </summary>
    public static SKColor GpuColor(string name) =>
        name.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) ? SKColor.Parse("#8fd61a")
        : name.Contains("AMD", StringComparison.OrdinalIgnoreCase) || name.Contains("Radeon", StringComparison.OrdinalIgnoreCase) ? SKColor.Parse("#ff6b5a")
        : SKColor.Parse("#6ea8ff");

    /// <summary>
    /// 【行為】依溫度挑顏色：70 °C 以下用 normal，85 °C 以下用警告色，再高用危險色。
    /// </summary>
    public static SKColor TempColor(float celsius, SKColor normal) =>
        celsius < 70 ? normal : celsius < 85 ? Warn : Danger;

    /// <summary>【行為】回傳同色但不透明度改成 alpha（0～1）的顏色。</summary>
    public static SKColor WithAlpha(this SKColor c, float alpha) =>
        c.WithAlpha((byte)Math.Clamp(alpha * 255f, 0, 255));

    private static SKTypeface Load(string[] families, SKFontStyleWeight weight)
    {
        foreach (string f in families)
        {
            var tf = SKTypeface.FromFamilyName(f, weight, SKFontStyleWidth.Normal, SKFontStyleSlant.Upright);
            if (tf is not null && string.Equals(tf.FamilyName, f, StringComparison.OrdinalIgnoreCase)) return tf;
        }
        return SKTypeface.FromFamilyName(families[^1], weight, SKFontStyleWidth.Normal, SKFontStyleSlant.Upright) ?? SKTypeface.Default;
    }
}
