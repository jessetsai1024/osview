using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering.Pages;

/// <summary>
/// 【職責】畫某一顆實體磁碟的頁面：使用中時間曲線、讀寫速率曲線（讀實線、寫虛線）、統計數字與規格表。
/// </summary>
internal static class DiskPage
{
    /// <summary>【行為】畫 disk 這顆磁碟的整頁；frac 給曲線平滑捲動用。</summary>
    public static void Draw(SKCanvas c, SKRect a, SystemSnapshot s, DiskSample disk, float frac)
    {
        var d = s.Static.Disks?.GetValueOrDefault(disk.Index);
        string title = disk.Letters.Length > 0 ? $"磁碟 {disk.Index} ({disk.Letters})" : $"磁碟 {disk.Index}";
        float y = PageKit.Header(c, a, title, d?.Model ?? d?.Type ?? "");

        var spec = new List<(string, string)>
        {
            ("容量", d?.Size is long sz ? Capacity(sz) : "—"),
            ("已格式化", d?.Formatted is long f ? Capacity(f) : "—"),
            ("系統磁碟", d is null ? "—" : d.IsSystem ? "是" : "否"),
            ("分頁檔", d is null ? "—" : d.HasPageFile ? "是" : "否"),
            ("類型", d?.Type ?? "—"),
        };
        float specH = 28 + spec.Count * 21 - 4;
        float bottomH = Math.Max(52, specH);
        float chartsBottom = a.Bottom - bottomH - 24;
        float avail = chartsBottom - y - 22 - 18 - 22;
        float h1 = avail * 0.56f, h2 = avail - h1;

        // 使用中時間
        float cy = PageKit.LabelRow(c, a.Left, a.Right, y, $"使用中時間（過去 {Format.Window(s.WindowSeconds)}）", "100%");
        var inner = PageKit.ChartCard(c, new SKRect(a.Left, cy, a.Right, cy + h1), Theme.Disk, disk.Active / 100f);
        Gfx.Series(c, inner, s.GetHistory(HistoryKeys.DiskActive(disk.Index)), 100, Theme.Disk, frac);

        // 傳輸速率
        var read = s.GetHistory(HistoryKeys.DiskRead(disk.Index));
        var write = s.GetHistory(HistoryKeys.DiskWrite(disk.Index));
        double peak = Math.Max(MaxOf(read), MaxOf(write));
        float scale = (float)Format.NiceMax(peak, 1024 * 1024);
        float ty = cy + h1 + 18;
        float lx = a.Left + Gfx.Text(c, "磁碟傳輸速率", a.Left, ty, 12, Theme.TextDim) + 18;
        lx = PageKit.Legend(c, lx, ty, Theme.Disk, "讀取");
        PageKit.Legend(c, lx, ty, Theme.DiskWrite, "寫入（虛線）");
        Gfx.Text(c, Format.Rate(scale), a.Right, ty, 12, Theme.TextDim, Theme.MonoFace, SKTextAlign.Right);
        var inner2 = PageKit.ChartCard(c, new SKRect(a.Left, ty + 22, a.Right, ty + 22 + h2), Theme.Disk, (float)Math.Min(1, Math.Max(disk.ReadBps, disk.WriteBps) / scale) * 0.6f);
        Gfx.Series(c, inner2, read, scale, Theme.Disk, frac);
        Gfx.Series(c, inner2, write, scale, Theme.DiskWrite, frac, fill: false, dashed: true);

        float bottomTop = a.Bottom - bottomH;
        var box = Gfx.SpecTable(c, a.Right, bottomTop + (bottomH - specH) / 2, spec);
        PageKit.StatGrid(c, a.Left, bottomTop + (bottomH - 52) / 2, box.Left - 32 - a.Left, 4, 66,
        [
            new("使用中時間", $"{disk.Active:0}%", Glow: Theme.Disk.WithAlpha(0.5f)),
            new("平均回應時間", $"{disk.AvgResponseMs:0.0} ms"),
            new("讀取速度", Format.Rate(disk.ReadBps), Theme.Disk),
            new("寫入速度", Format.Rate(disk.WriteBps), Theme.DiskWrite),
        ], 24);
    }

    private static string Capacity(long bytes)
    {
        double gb = bytes / 1024.0 / 1024 / 1024;
        return gb >= 1024 ? $"{gb / 1024:0.0} TB" : $"{gb:0} GB";
    }

    private static double MaxOf(float[]? h)
    {
        if (h is null) return 0;
        double m = 0;
        foreach (float v in h) if (!float.IsNaN(v) && v > m) m = v;
        return m;
    }
}
