using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering.Pages;

/// <summary>
/// 【職責】畫記憶體頁：使用量曲線、記憶體組成長條（使用中／已修改／待命／可用）、統計數字與規格表。
/// </summary>
internal static class MemoryPage
{
    private static readonly SKColor InUseTop = SKColor.Parse("#c6a6ff");
    private static readonly SKColor InUseBottom = SKColor.Parse("#8f63f0");

    /// <summary>【行為】在 area 內畫整頁；frac 給曲線平滑捲動用。</summary>
    public static void Draw(SKCanvas c, SKRect a, SystemSnapshot s, float frac)
    {
        var m = s.Memory;
        var details = s.Static.Memory;
        string sub = $"{s.Static.InstalledMemory / 1024.0 / 1024 / 1024:0.0} GB" + (details?.Type is string t ? $" {t}" : "");
        float y = PageKit.Header(c, a, "記憶體", sub);

        var spec = new List<(string, string)>
        {
            ("速度", details?.SpeedMTs is int sp ? $"{sp} MT/s" : "—"),
            ("已使用的插槽", details?.SlotsUsed is int used ? (details.SlotsTotal is int tot && tot > 0 ? $"{used} / {tot}" : $"{used}") : "—"),
            ("外型規格", details?.FormFactor ?? "—"),
            ("硬體保留", details is null ? "—" : $"{details.HardwareReserved / 1024.0 / 1024:0} MB"),
        };
        float bottomH = Math.Max(2 * 52 + 14, 28 + spec.Count * 21 - 4);
        const float compH = 96;
        float chartBottom = a.Bottom - bottomH - 24 - compH - 18;

        // 使用量曲線
        float cy = PageKit.LabelRow(c, a.Left, a.Right, y, $"記憶體使用量（過去 {Format.Window(s.WindowSeconds)}）", Format.Bytes(m.Total));
        var card = new SKRect(a.Left, cy, a.Right, chartBottom);
        var inner = PageKit.ChartCard(c, card, Theme.Memory, m.Percent / 100f);
        Gfx.Series(c, inner, s.GetHistory(HistoryKeys.MemoryPercent), 100, Theme.Memory, frac);

        // 組成長條
        float by = chartBottom + 18;
        Gfx.Text(c, "記憶體組成", a.Left, by, 12, Theme.TextDim);
        var bar = new SKRect(a.Left, by + 22, a.Right, by + 22 + 38);
        DrawComposition(c, bar, m);
        float lx = a.Left;
        float ly = bar.Bottom + 12;
        lx = PageKit.Legend(c, lx, ly, Theme.Memory, $"使用中 {Format.Bytes(m.InUse)}");
        lx = PageKit.Legend(c, lx, ly, Theme.Warn, $"已修改 {Format.Bytes(m.Modified)}");
        lx = PageKit.Legend(c, lx, ly, Theme.Memory.WithAlpha(0.4f), $"待命 {Format.Bytes(m.Standby)}");
        PageKit.Legend(c, lx, ly, SKColors.White.WithAlpha(0.15f), $"可用 {Format.Bytes(m.Free)}");

        // 底部統計與規格
        float bottomTop = a.Bottom - bottomH;
        var box = Gfx.SpecTable(c, a.Right, bottomTop + (bottomH - (28 + spec.Count * 21 - 4)) / 2, spec);
        PageKit.StatGrid(c, a.Left, bottomTop + (bottomH - 118) / 2, box.Left - 32 - a.Left, 3, 66,
        [
            new("使用中", Format.Bytes(m.InUse), Glow: Theme.Memory.WithAlpha(0.6f)),
            new("可用", Format.Bytes(m.Available)),
            new("已認可", $"{Format.Gb(m.Committed)} / {Format.Gb(m.CommitLimit)} GB"),
            new("已快取", Format.Bytes(m.Cached)),
            new("分頁集區", Format.Bytes(m.PagedPool)),
            new("非分頁集區", Format.Bytes(m.NonPagedPool)),
        ], 24);
    }

    private static void DrawComposition(SKCanvas c, SKRect bar, MemorySample m)
    {
        Gfx.FillRound(c, bar, 8, Theme.CardFill);
        double total = Math.Max(1, m.Total);
        float wUse = (float)(bar.Width * m.InUse / total);
        float wMod = (float)(bar.Width * m.Modified / total);
        float wStb = (float)(bar.Width * m.Standby / total);

        c.Save();
        using (var clip = new SKRoundRect(bar, 8))
            c.ClipRoundRect(clip, antialias: true);

        var rUse = new SKRect(bar.Left, bar.Top, bar.Left + wUse, bar.Bottom);
        using (var glow = new SKPaint { Color = Theme.Memory.WithAlpha(0.7f), MaskFilter = Gfx.Blur(8), IsAntialias = true })
            c.DrawRect(rUse, glow);
        using (var shader = SKShader.CreateLinearGradient(new SKPoint(0, bar.Top), new SKPoint(0, bar.Bottom), [InUseTop, InUseBottom], null, SKShaderTileMode.Clamp))
        using (var p = new SKPaint { Shader = shader, IsAntialias = true })
            c.DrawRect(rUse, p);

        var rMod = new SKRect(rUse.Right, bar.Top, rUse.Right + wMod, bar.Bottom);
        using (var p = new SKPaint { Color = Theme.Warn })
            c.DrawRect(rMod, p);

        // 待命：淡紫底加斜線，表示「還在快取、隨時可收回」
        var rStb = new SKRect(rMod.Right, bar.Top, rMod.Right + wStb, bar.Bottom);
        using (var p = new SKPaint { Color = Theme.Memory.WithAlpha(0.18f) })
            c.DrawRect(rStb, p);
        c.Save();
        c.ClipRect(rStb);
        using (var hatch = new SKPaint { Color = Theme.Memory.WithAlpha(0.35f), StrokeWidth = 4, IsAntialias = true })
            for (float x = rStb.Left - bar.Height; x < rStb.Right; x += 12)
                c.DrawLine(x, bar.Bottom, x + bar.Height, bar.Top, hatch);
        c.Restore();

        c.Restore();
        Gfx.StrokeRound(c, bar, 8, Theme.Memory.WithAlpha(0.4f));
    }
}
