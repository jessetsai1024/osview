using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering.Pages;

/// <summary>
/// 【職責】畫 NPU 頁：使用率曲線（閒置時中央顯示一顆會呼吸的提示）、共用記憶體曲線、統計數字與規格表。
/// </summary>
internal static class NpuPage
{
    /// <summary>
    /// 【行為】畫 NPU 整頁；frac 給曲線平滑捲動用，time 給閒置提示燈的呼吸動畫用（秒，任意起點）。
    /// </summary>
    public static void Draw(SKCanvas c, SKRect a, SystemSnapshot s, NpuSample npu, float frac, double time)
    {
        var drv = s.Static.Drivers?.GetValueOrDefault(npu.Name);
        float y = PageKit.Header(c, a, "NPU 0", npu.Name);
        long limit = s.Static.NpuSharedLimit;

        var spec = new List<(string, string)>
        {
            ("驅動程式版本", drv?.Version ?? "—"),
            ("驅動程式日期", drv?.Date is DateTime dt ? dt.ToString("yyyy/M/d") : "—"),
            ("實體位置", drv?.Location ?? "—"),
        };
        float specH = 28 + spec.Count * 21 - 4;
        float bottomH = Math.Max(52, specH);
        float chartsBottom = a.Bottom - bottomH - 24;
        float avail = chartsBottom - y - 22 - 18 - 22;
        float h1 = avail * 0.72f, h2 = avail - h1;

        float cy = PageKit.LabelRow(c, a.Left, a.Right, y, $"使用率（過去 {Format.Window(s.WindowSeconds)}）", "100%");
        var card = new SKRect(a.Left, cy, a.Right, cy + h1);
        var inner = PageKit.ChartCard(c, card, Theme.Npu, npu.Usage / 100f);
        Gfx.Series(c, inner, s.GetHistory(HistoryKeys.NpuUsage), 100, Theme.Npu, frac);
        if (npu.Usage < 0.5f) IdlePill(c, card, time);

        float my = PageKit.LabelRow(c, a.Left, a.Right, cy + h1 + 18, "共用記憶體使用量", Format.Bytes(limit));
        var inner2 = PageKit.ChartCard(c, new SKRect(a.Left, my, a.Right, my + h2), Theme.Npu, 0, 2, 10, 8);
        Gfx.Series(c, inner2, s.GetHistory(HistoryKeys.NpuShared), limit, Theme.Npu, frac, glow: false);

        float bottomTop = a.Bottom - bottomH;
        var box = Gfx.SpecTable(c, a.Right, bottomTop + (bottomH - specH) / 2, spec);
        bool busy = npu.Usage >= 0.5f;
        PageKit.StatGrid(c, a.Left, bottomTop + (bottomH - 52) / 2, box.Left - 32 - a.Left, 3, 66,
        [
            new("使用率", $"{npu.Usage:0}%", Glow: Theme.Npu.WithAlpha(0.5f)),
            new("共用記憶體", $"{Format.Gb(npu.SharedUsed)} / {Format.Gb(limit)} GB"),
            new("狀態", busy ? "運作中" : "閒置", Theme.Npu),
        ], 24);
    }

    private static void IdlePill(SKCanvas c, SKRect card, double time)
    {
        const string text = "閒置中，等待 AI 工作負載";
        float tw = Gfx.Measure(text, 14);
        float w = tw + 18 + 18 + 18, h = 40;
        var r = new SKRect(card.MidX - w / 2, card.MidY - h / 2, card.MidX + w / 2, card.MidY + h / 2);
        Gfx.FillRound(c, r, h / 2, Theme.Background.WithAlpha(0.85f));
        Gfx.StrokeRound(c, r, h / 2, Theme.Npu.WithAlpha(0.35f));
        // 呼吸燈：2.4 秒一個週期
        float breath = 0.35f + 0.65f * (float)(0.5 + 0.5 * Math.Cos(time * Math.PI * 2 / 2.4));
        var dot = new SKPoint(r.Left + 22, r.MidY);
        using (var g = new SKPaint { Color = Theme.Npu.WithAlpha(breath), IsAntialias = true, MaskFilter = Gfx.Blur(4) })
            c.DrawCircle(dot, 6, g);
        using (var p = new SKPaint { Color = Theme.Npu.WithAlpha(breath), IsAntialias = true })
            c.DrawCircle(dot, 4, p);
        Gfx.Text(c, text, r.Left + 36, r.MidY - 10, 14, Theme.TextSoft);
    }
}
