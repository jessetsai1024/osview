using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering.Pages;

/// <summary>
/// 【職責】畫某一張 GPU 的頁面：四個引擎曲線（2×2）、專用與共用記憶體曲線、溫度弧形儀表（讀不到溫度時改成使用率環）、
///   統計數字與規格表。代表色依廠商（NVIDIA 綠、Intel 藍）。
/// </summary>
internal static class GpuPage
{
    // 專用記憶體小於這個量（內顯從系統記憶體切出的一小塊）就不畫專用記憶體圖，同工作管理員的內顯頁
    private const long MinDedicated = 512L * 1024 * 1024;

    /// <summary>【行為】畫 gpu 這張卡的整頁；frac 給曲線平滑捲動用。</summary>
    public static void Draw(SKCanvas c, SKRect a, SystemSnapshot s, GpuSample gpu, float frac)
    {
        var info = s.Static.Gpus.First(g => g.Index == gpu.Index);
        var color = Theme.GpuColor(gpu.Name);
        float y = PageKit.Header(c, a, $"GPU {gpu.Index}", gpu.Name);
        var drv = s.Static.Drivers?.GetValueOrDefault(gpu.Name);
        bool hasDedicated = info.DedicatedTotal >= MinDedicated;

        var spec = new List<(string, string)>
        {
            ("驅動程式版本", drv?.Version ?? "—"),
            ("驅動程式日期", drv?.Date is DateTime dt ? dt.ToString("yyyy/M/d") : "—"),
            ("DirectX 版本", "12"),
            ("實體位置", drv?.Location ?? "—"),
        };
        float specH = 28 + spec.Count * 21 - 4;
        const float gaugeSize = 150;
        float bottomH = Math.Max(gaugeSize, specH);
        const float memH = 56;
        float memTop = a.Bottom - bottomH - 22 - memH - 22;
        float engAvail = memTop - 16 - y - 2 * 22 - 12;
        float engH = engAvail / 2;

        // 引擎 2×2
        const float gap = 14;
        float colW = (a.Width - gap) / 2;
        for (int i = 0; i < gpu.Engines.Count && i < 4; i++)
        {
            var e = gpu.Engines[i];
            float ex = a.Left + (i % 2) * (colW + gap);
            float ey = y + (i / 2) * (22 + engH + 12);
            Gfx.Text(c, EngineName(e.Type), ex, ey, 12, Theme.TextDim);
            Gfx.Text(c, $"{e.Usage:0}%", ex + colW, ey, 12, Theme.Text, Theme.MonoFace, SKTextAlign.Right);
            var inner = PageKit.ChartCard(c, new SKRect(ex, ey + 22, ex + colW, ey + 22 + engH), color, e.Usage / 100f);
            Gfx.Series(c, inner, s.GetHistory(HistoryKeys.GpuEngine(gpu.Index, e.Type)), 100, color, frac);
        }

        // 記憶體曲線
        var mems = new List<(string Label, long Total, string Key)>();
        if (hasDedicated) mems.Add(("專用 GPU 記憶體使用量", info.DedicatedTotal, HistoryKeys.GpuDedicated(gpu.Index)));
        mems.Add(("共用 GPU 記憶體使用量", info.SharedTotal, HistoryKeys.GpuShared(gpu.Index)));
        float mw = (a.Width - gap * (mems.Count - 1)) / mems.Count;
        for (int i = 0; i < mems.Count; i++)
        {
            var (label, total, key) = mems[i];
            float mx = a.Left + i * (mw + gap);
            PageKit.LabelRow(c, mx, mx + mw, memTop, label, Format.Bytes(total));
            var inner = PageKit.ChartCard(c, new SKRect(mx, memTop + 22, mx + mw, memTop + 22 + memH), color, 0, 2, 10, 8);
            Gfx.Series(c, inner, s.GetHistory(key), total, color, frac, glow: false);
        }

        // 底部：儀表、統計、規格
        float bottomTop = a.Bottom - bottomH;
        var box = Gfx.SpecTable(c, a.Right, bottomTop + (bottomH - specH) / 2, spec);
        var center = new SKPoint(a.Left + gaugeSize / 2, bottomTop + bottomH / 2);
        if (gpu.Temp is float t)
        {
            var tc = Theme.TempColor(t, color);
            Gfx.Ring(c, center, 62, 11, t / 100f, tc, 135, 270);
            Gfx.Text(c, $"{t:0} °C", center.X, center.Y - 22, 30, Theme.Text, Theme.MonoBold, SKTextAlign.Center);
            Gfx.Text(c, "GPU 溫度", center.X, center.Y + 16, 12, Theme.TextDim, Theme.UiFace, SKTextAlign.Center);
        }
        else
        {
            Gfx.Ring(c, center, 62, 11, gpu.Usage / 100f, color);
            Gfx.Text(c, $"{gpu.Usage:0}%", center.X, center.Y - 22, 30, Theme.Text, Theme.MonoBold, SKTextAlign.Center);
            Gfx.Text(c, "使用率", center.X, center.Y + 16, 12, Theme.TextDim, Theme.UiFace, SKTextAlign.Center);
        }

        float statsLeft = a.Left + gaugeSize + 28;
        var stats = new List<StatItem>
        {
            new("使用率", $"{gpu.Usage:0}%", Glow: color.WithAlpha(0.5f)),
            hasDedicated
                ? new("專用 GPU 記憶體", $"{Format.Gb(gpu.DedicatedUsed)} / {Format.Gb(info.DedicatedTotal)} GB")
                : new("GPU 溫度", Format.Temp(gpu.Temp)),
            new("共用 GPU 記憶體", $"{Format.Gb(gpu.SharedUsed)} / {Format.Gb(info.SharedTotal)} GB"),
            new("GPU 記憶體", $"{Format.Gb(gpu.DedicatedUsed + gpu.SharedUsed)} GB"),
        };
        PageKit.StatGrid(c, statsLeft, bottomTop + (bottomH - 112) / 2, box.Left - 28 - statsLeft, 2, 62, stats, 22);
    }

    /// <summary>【行為】PDH 引擎種類轉顯示名稱，例如 VideoDecode 轉成「Video Decode」。</summary>
    public static string EngineName(string type) => type switch
    {
        "VideoEncode" => "Video Encode",
        "VideoDecode" => "Video Decode",
        "VideoProcessing" => "Video Processing",
        _ => type,
    };
}
