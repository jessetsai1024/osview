using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering.Pages;

/// <summary>
/// 【職責】畫某一張網路介面卡的頁面：輸送量曲線（接收實線填色、傳送虛線）、傳送與接收大數字、規格表。
/// </summary>
internal static class NetworkPage
{
    /// <summary>【行為】畫 nic 這張網卡的整頁；frac 給曲線平滑捲動用。</summary>
    public static void Draw(SKCanvas c, SKRect a, SystemSnapshot s, NicSample nic, float frac)
    {
        float y = PageKit.Header(c, a, KindName(nic.Kind), nic.Description);

        var spec = new List<(string, string)>
        {
            ("介面卡名稱", nic.Name),
            ("連線類型", KindName(nic.Kind)),
            ("IPv4 位址", nic.IPv4 ?? "—"),
            ("IPv6 位址", nic.IPv6 ?? "—"),
        };
        float specH = 28 + spec.Count * 21 - 4;
        float bottomH = Math.Max(70, specH);

        var recv = s.GetHistory(HistoryKeys.NicRecv(nic.Key));
        var send = s.GetHistory(HistoryKeys.NicSend(nic.Key));
        double peakBits = Math.Max(MaxOf(recv), MaxOf(send)) * 8;
        double scaleBits = Format.NiceMax(peakBits, 100_000);
        float scaleBytes = (float)(scaleBits / 8);

        float lx = a.Left + Gfx.Text(c, $"輸送量（過去 {Format.Window(s.WindowSeconds)}）", a.Left, y, 12, Theme.TextDim) + 18;
        lx = PageKit.Legend(c, lx, y, Theme.Network, "接收");
        PageKit.Legend(c, lx, y, Theme.NetworkSend, "傳送（虛線）");
        Gfx.Text(c, Format.Bits(scaleBytes), a.Right, y, 12, Theme.TextDim, Theme.MonoFace, SKTextAlign.Right);
        var card = new SKRect(a.Left, y + 22, a.Right, a.Bottom - bottomH - 24);
        var inner = PageKit.ChartCard(c, card, Theme.Network, (float)Math.Min(1, Math.Max(nic.RecvBps, nic.SendBps) / scaleBytes) * 0.7f);
        Gfx.Series(c, inner, recv, scaleBytes, Theme.Network, frac);
        Gfx.Series(c, inner, send, scaleBytes, Theme.NetworkSend, frac, fill: false, dashed: true);

        float bottomTop = a.Bottom - bottomH;
        Gfx.SpecTable(c, a.Right, bottomTop + (bottomH - specH) / 2, spec);
        float sy = bottomTop + (bottomH - 62) / 2;
        BigStat(c, a.Left, sy, "傳送", Format.Bits(nic.SendBps), Theme.NetworkSend);
        BigStat(c, a.Left + 260, sy, "接收", Format.Bits(nic.RecvBps), Theme.Network);
    }

    private static void BigStat(SKCanvas c, float x, float y, string label, string value, SKColor color)
    {
        using (var p = new SKPaint { Color = color, IsAntialias = true })
            c.DrawRoundRect(new SKRect(x, y, x + 3, y + 62), 1.5f, 1.5f, p);
        Gfx.Text(c, label, x + 14, y, 12, Theme.TextDim);
        Gfx.GlowText(c, value, x + 14, y + 20, 34, Theme.Text, color.WithAlpha(0.45f), Theme.MonoBold);
    }

    /// <summary>【行為】網卡種類的顯示名稱：乙太網路、Wi-Fi，其他種類回傳「網路」。</summary>
    public static string KindName(NicKind k) => k switch { NicKind.Ethernet => "乙太網路", NicKind.WiFi => "Wi-Fi", _ => "網路" };

    private static double MaxOf(float[]? h)
    {
        if (h is null) return 0;
        double m = 0;
        foreach (float v in h) if (!float.IsNaN(v) && v > m) m = v;
        return m;
    }
}
