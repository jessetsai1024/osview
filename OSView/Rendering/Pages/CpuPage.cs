using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering.Pages;

/// <summary>
/// 【職責】畫 CPU 頁：逐核心使用率卡片（P-core 在前、E-core 在後，各自分色）、整體使用率環、統計數字與規格表。
///   版面依核准的 mockup「CPU 頁」。
/// </summary>
internal static class CpuPage
{
    private const int Columns = 6;

    /// <summary>
    /// 【行為】在 area 內畫整頁。frac 是距離最新取樣過了幾分之一個取樣間隔（給曲線平滑捲動用）。
    ///   核心卡片外框的亮度跟著 s 裡的使用率走；要它不閃，傳進來的 s 應是 DisplaySmoother 平滑過的快照。
    /// </summary>
    public static void Draw(SKCanvas c, SKRect a, SystemSnapshot s, float frac)
    {
        var topo = s.Static.Cpu;
        float y = PageKit.Header(c, a, "CPU", topo.Name);

        // 圖例列
        float lx = a.Left + Gfx.Text(c, $"過去 {Format.Window(s.WindowSeconds)}的使用率 %", a.Left, y, 12, Theme.TextDim) + 18;
        lx = PageKit.Legend(c, lx, y, Theme.PCore, $"P-core × {topo.PerformanceCoreCount}　效能核心");
        if (topo.EfficientCoreCount > 0)
            PageKit.Legend(c, lx, y, Theme.ECore, $"E-core × {topo.EfficientCoreCount}　節能核心");
        Gfx.Text(c, "100%", a.Right, y, 12, Theme.TextDim, Theme.MonoFace, SKTextAlign.Right);
        y += 30;

        // 底部區塊高度由規格表決定（比環高）
        var spec = SpecRows(s);
        float bottomH = Math.Max(168, 28 + spec.Count * 21 - 4);
        float gridBottom = a.Bottom - bottomH - 22;

        // 核心卡片：P 在前、E 在後，各自依作業系統順序
        var order = topo.Cores.Where(k => k.IsPerformance).Concat(topo.Cores.Where(k => !k.IsPerformance)).ToList();
        int rows = (order.Count + Columns - 1) / Columns;
        const float gap = 10;
        float cardW = (a.Width - gap * (Columns - 1)) / Columns;
        // 卡片高度跟著視窗長，但不超過寬度的 0.75 倍，免得大螢幕上變成細長條
        float cardH = Math.Clamp((gridBottom - y - gap * (rows - 1)) / rows, 70, Math.Max(70, cardW * 0.75f));
        int pIdx = 0, eIdx = 0;
        for (int i = 0; i < order.Count; i++)
        {
            var core = order[i];
            float cx = a.Left + (i % Columns) * (cardW + gap);
            float cy = y + (i / Columns) * (cardH + gap);
            string label = core.IsPerformance ? $"P{pIdx++}" : $"E{eIdx++}";
            DrawCore(c, new SKRect(cx, cy, cx + cardW, cy + cardH), core, label, s, frac);
        }

        // 底部：整體使用率環、統計數字、規格表；緊接在卡片下方，卡片長不滿時不留一大片空白
        float gridEnd = y + rows * cardH + (rows - 1) * gap;
        float by = Math.Min(a.Bottom - bottomH, gridEnd + 22);
        var specBox = Gfx.SpecTable(c, a.Right, by + (bottomH - (28 + spec.Count * 21 - 4)) / 2, spec);
        var ringCenter = new SKPoint(a.Left + 84, by + bottomH / 2);
        Gfx.Ring(c, ringCenter, 70, 12, s.Cpu.Total / 100f, Theme.PCore);
        Gfx.Text(c, $"{s.Cpu.Total:0}%", ringCenter.X, ringCenter.Y - 30, 40, Theme.Text, Theme.MonoBold, SKTextAlign.Center);
        Gfx.Text(c, "整體使用率", ringCenter.X, ringCenter.Y + 20, 12, Theme.TextDim, Theme.UiFace, SKTextAlign.Center);

        float statsLeft = a.Left + 168 + 32;
        float statsW = specBox.Left - 32 - statsLeft;
        float statsTop = by + (bottomH - 2 * 52 - 14) / 2;
        float? pkg = s.Cpu.PackageTemp;
        var tempColor = pkg is float t ? Theme.TempColor(t, Theme.PCore) : Theme.TextDim;
        PageKit.StatGrid(c, statsLeft, statsTop, statsW, 3, 66,
        [
            new("速度", $"{s.Cpu.SpeedGHz:0.00} GHz"),
            new("處理程序", $"{s.Cpu.Processes}"),
            new("執行緒", $"{s.Cpu.Threads}"),
            new("控制代碼", $"{s.Cpu.Handles}"),
            new("運作時間", Format.Uptime(s.Cpu.Uptime)),
            new("封裝溫度", Format.Temp(pkg), tempColor, pkg is null ? null : tempColor.WithAlpha(0.7f)),
        ]);
    }

    private static void DrawCore(SKCanvas c, SKRect r, CoreInfo core, string label, SystemSnapshot s, float frac)
    {
        var color = core.IsPerformance ? Theme.PCore : Theme.ECore;
        float u = s.Cpu.PerCore.ElementAtOrDefault(core.Index) / 100f;
        Gfx.Card(c, r, 10, color.WithAlpha(0.12f + u * 0.55f), 4 + u * 28, color.WithAlpha(0.06f + u * 0.4f));

        float top = r.Top + 7;
        Gfx.Text(c, label, r.Left + 9, top, 11, color, Theme.MonoBold);
        Gfx.Text(c, $"{u * 100:0}%", r.Right - 9, top, 12, Theme.Text, Theme.MonoFace, SKTextAlign.Right);
        float? temp = s.Cpu.CoreTemps.ElementAtOrDefault(core.Index);
        if (temp is float t)
            Gfx.Text(c, $"{t:0}°", r.MidX, top, 11, Theme.TempColor(t, Theme.TextDim), Theme.MonoFace, SKTextAlign.Center);

        var chart = new SKRect(r.Left + 9, top + 20, r.Right - 9, r.Bottom - 8);
        Gfx.Grid(c, chart, 4, 6);
        Gfx.Series(c, chart, s.GetHistory(HistoryKeys.CpuCore(core.Index)), 100, color, frac);
    }

    private static List<(string, string)> SpecRows(SystemSnapshot s)
    {
        var t = s.Static.Cpu;
        static string Mb(long b) => $"{b / 1024.0 / 1024:0.0} MB";
        string cores = t.EfficientCoreCount > 0 ? $"{t.Cores.Count} ({t.PerformanceCoreCount}P + {t.EfficientCoreCount}E)" : $"{t.Cores.Count}";
        return
        [
            ("基本速度", s.Static.BaseGHz > 0 ? $"{s.Static.BaseGHz:0.00} GHz" : "—"),
            ("插槽", $"{t.Sockets}"),
            ("核心數目", cores),
            ("邏輯處理器", $"{t.LogicalProcessors}"),
            ("虛擬化", s.Static.VirtualizationEnabled ? "已啟用" : "已停用"),
            ("L1 快取", Mb(t.CacheBytesByLevel[0])),
            ("L2 快取", Mb(t.CacheBytesByLevel[1])),
            ("L3 快取", Mb(t.CacheBytesByLevel[2])),
        ];
    }
}

#region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 核心卡片外框亮度直接用當次取樣的使用率時，一秒 5 次的 E-core 零碎負載讓外框一閃一閃。
//   現在平滑由 Dashboard 的 DisplaySmoother 統一做（數字與外框都平滑、曲線維持真實值），這裡不要再自己做一層。
#endregion
