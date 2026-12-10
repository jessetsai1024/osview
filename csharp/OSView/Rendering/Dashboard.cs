using OSView.Rendering.Pages;
using OSView.Sampling;
using SkiaSharp;

namespace OSView.Rendering;

/// <summary>頁面種類；與 PageRef.Id 一起決定是哪一頁。</summary>
internal enum PageKind
{
    /// <summary>CPU 頁。</summary>
    Cpu,
    /// <summary>記憶體頁。</summary>
    Memory,
    /// <summary>某顆磁碟，Id 是磁碟編號。</summary>
    Disk,
    /// <summary>某張網卡，Id 是 PDH 執行個體名稱。</summary>
    Network,
    /// <summary>NPU 頁。</summary>
    Npu,
    /// <summary>某張 GPU，Id 是 GPU 編號。</summary>
    Gpu,
}

/// <summary>指向某一頁：種類加識別字（磁碟、GPU 是編號字串，網卡是 PDH 名稱，其他為空字串）。</summary>
internal sealed record PageRef(PageKind Kind, string Id = "");

/// <summary>
/// 【職責】整個內容區（標題列以下）的畫面：背景、左側裝置清單（含迷你即時圖）、右側目前選取的頁面；
///   也負責側欄的點擊判定與鍵盤切頁。
/// 【生命週期】主視窗與 --dump 各建一顆；Selected 會跨影格保留。
/// 【執行緒】只在繪圖執行緒上用。
/// 【設計備註】側欄項目每一影格依快照重建（磁碟、網卡數量會變），點擊判定用上一影格畫出來的位置。
/// </summary>
internal sealed class Dashboard
{
    private const float ItemHeight = 56, ItemGap = 4, ListTop = 14, ListPadX = 10;
    private readonly List<(SKRect Rect, PageRef Page)> _hitRects = [];
    private readonly DisplaySmoother _smoother = new();
    private SKPoint? _hover;
    // 依前進速度切好的快照只在快照或速度變了才重切（取樣 5 次/秒、畫面 60 fps，不必每格都切）
    private SystemSnapshot? _viewSource, _view;
    private int _viewSpeed;

    /// <summary>目前選取的頁面；指向已不存在的裝置時，畫面會自動退回 CPU 頁。</summary>
    public PageRef Selected { get; set; } = new(PageKind.Cpu);

    /// <summary>
    /// 曲線前進速度（倍數，SystemSnapshot.AllowedSpeeds 之一）：曲線涵蓋 60 ÷ 倍數 秒，與取樣頻率無關。
    /// 下一個影格生效，已收集的歷史不受影響。不在允許清單裡的值會被當成預設值。
    /// </summary>
    public int Speed { get; set; } = SystemSnapshot.DefaultSpeed;

    /// <summary>
    /// 【行為】畫一整個影格。size 是內容區大小（DIP）；snapshot 為 null 時畫「正在收集資料」。
    ///   now 用來算曲線平滑捲動的位移（以快照的取樣間隔為單位）與動畫時間；曲線固定比快照時間晚一個取樣間隔，
    ///   所以快照晚到不到一個間隔時捲動不會停頓。
    ///   畫面上的數字與 CPU 核心外框亮度是平滑後的顯示值（約 0.5 秒追上取樣值），曲線是真實取樣值；
    ///   所以每個影格都要呼叫一次，平滑才會照時間前進。
    /// </summary>
    public void Draw(SKCanvas c, SKSize size, SystemSnapshot? s, DateTime now)
    {
        if (s is not null)
        {
            int speed = SystemSnapshot.AllowedSpeeds.Contains(Speed) ? Speed : SystemSnapshot.DefaultSpeed;
            if (!ReferenceEquals(s, _viewSource) || speed != _viewSpeed)
            {
                _view = s.WithView(SystemSnapshot.WindowSecondsFor(speed));
                _viewSource = s;
                _viewSpeed = speed;
            }
            s = _smoother.Apply(_view!, now.Ticks / (double)TimeSpan.TicksPerSecond);
        }
        var accent = s is null ? Theme.PCore : AccentOf(Selected, s);
        DrawBackground(c, size, accent);
        if (s is null)
        {
            Gfx.Text(c, "正在收集資料…", size.Width / 2, size.Height / 2 - 12, 16, Theme.TextDim, Theme.UiFace, SKTextAlign.Center);
            return;
        }

        // 曲線固定晚一個取樣間隔顯示：資料晚到（取樣耗時有快有慢）時曲線照樣等速前進，不會停住再跳一格；
        // 最新一點先在右緣外，一個間隔內滑進來
        float frac = (float)Math.Clamp((now - s.Time).TotalSeconds * s.SamplesPerSecond - 1, -1, 1);
        var items = BuildItems(s);
        if (!items.Any(i => i.Page == Selected)) Selected = new PageRef(PageKind.Cpu);
        DrawSidebar(c, size, items, frac);

        var area = new SKRect(Theme.SidebarWidth + 28, 22, size.Width - 28, size.Height - 22);
        c.Save();
        c.ClipRect(new SKRect(Theme.SidebarWidth, 0, size.Width, size.Height));
        DrawPage(c, area, s, frac, (now - DateTime.Today).TotalSeconds);
        c.Restore();
    }

    /// <summary>【行為】回傳點在側欄哪一項上；不在任何一項上時回傳 null。用的是上一影格的位置。</summary>
    public PageRef? HitTest(SKPoint p)
    {
        foreach (var (r, page) in _hitRects)
            if (r.Contains(p)) return page;
        return null;
    }

    /// <summary>【行為】記下滑鼠位置給懸停效果用；離開內容區時傳 null。</summary>
    public void SetHover(SKPoint? p) => _hover = p;

    /// <summary>【行為】依側欄順序往上（delta 為負）或往下切換選取頁；到頭時停住不循環。</summary>
    public void Step(int delta)
    {
        if (_hitRects.Count == 0) return;
        int i = _hitRects.FindIndex(h => h.Page == Selected);
        i = Math.Clamp((i < 0 ? 0 : i) + delta, 0, _hitRects.Count - 1);
        Selected = _hitRects[i].Page;
    }

    private void DrawPage(SKCanvas c, SKRect a, SystemSnapshot s, float frac, double time)
    {
        switch (Selected.Kind)
        {
            case PageKind.Cpu:
                CpuPage.Draw(c, a, s, frac);
                break;
            case PageKind.Memory:
                MemoryPage.Draw(c, a, s, frac);
                break;
            case PageKind.Disk when s.Disks.FirstOrDefault(d => d.Index.ToString() == Selected.Id) is { } disk:
                DiskPage.Draw(c, a, s, disk, frac);
                break;
            case PageKind.Network when s.Nics.FirstOrDefault(n => n.Key == Selected.Id) is { } nic:
                NetworkPage.Draw(c, a, s, nic, frac);
                break;
            case PageKind.Npu when s.Npu is { } npu:
                NpuPage.Draw(c, a, s, npu, frac, time);
                break;
            case PageKind.Gpu when s.Gpus.FirstOrDefault(g => g.Index.ToString() == Selected.Id) is { } gpu:
                GpuPage.Draw(c, a, s, gpu, frac);
                break;
        }
    }

    private static void DrawBackground(SKCanvas c, SKSize size, SKColor accent)
    {
        c.Clear(Theme.Background);
        // 右上角帶目前頁面代表色的光暈、左下角淡淡的青色，仿 mockup 的兩個 radial-gradient
        using (var sh = SKShader.CreateRadialGradient(new SKPoint(size.Width * 0.85f, -size.Height * 0.1f), size.Width * 0.6f,
                   [accent.WithAlpha(0.13f), accent.WithAlpha(0f)], null, SKShaderTileMode.Clamp))
        using (var p = new SKPaint { Shader = sh })
            c.DrawRect(new SKRect(0, 0, size.Width, size.Height), p);
        using (var sh = SKShader.CreateRadialGradient(new SKPoint(size.Width * 0.1f, size.Height * 1.1f), size.Width * 0.45f,
                   [Theme.PCore.WithAlpha(0.06f), Theme.PCore.WithAlpha(0f)], null, SKShaderTileMode.Clamp))
        using (var p = new SKPaint { Shader = sh })
            c.DrawRect(new SKRect(0, 0, size.Width, size.Height), p);
    }

    private void DrawSidebar(SKCanvas c, SKSize size, List<SideItem> items, float frac)
    {
        using (var p = new SKPaint { Color = SKColors.White.WithAlpha(0.025f) })
            c.DrawRect(new SKRect(0, 0, Theme.SidebarWidth, size.Height), p);
        using (var p = new SKPaint { Color = SKColors.White.WithAlpha(0.05f), StrokeWidth = 1 })
            c.DrawLine(Theme.SidebarWidth - 0.5f, 0, Theme.SidebarWidth - 0.5f, size.Height, p);

        _hitRects.Clear();
        float y = ListTop;
        foreach (var it in items)
        {
            var r = new SKRect(ListPadX, y, Theme.SidebarWidth - ListPadX, y + ItemHeight);
            _hitRects.Add((r, it.Page));
            bool sel = it.Page == Selected;
            if (sel)
            {
                Gfx.FillRound(c, r, 10, it.Color.WithAlpha(0.10f));
                c.Save();
                using (var rr = new SKRoundRect(r, 10)) c.ClipRoundRect(rr, antialias: true);
                using (var p = new SKPaint { Color = it.Color })
                    c.DrawRect(new SKRect(r.Left, r.Top, r.Left + 3, r.Bottom), p);
                c.Restore();
            }
            else if (_hover is SKPoint h && r.Contains(h))
            {
                Gfx.FillRound(c, r, 10, SKColors.White.WithAlpha(0.05f));
            }

            var spark = new SKRect(r.Left + 12, r.Top + 8, r.Left + 12 + 64, r.Top + 8 + 40);
            Gfx.FillRound(c, spark, 4, SKColors.Black.WithAlpha(0.35f));
            Gfx.StrokeRound(c, spark, 4, it.Color.WithAlpha(0.35f));
            var inner = spark;
            inner.Inflate(-1, -1);
            Gfx.Series(c, inner, it.History, it.Max, it.Color, frac, fill: true, glow: false, width: 1.3f);

            float tx = spark.Right + 12, tw = r.Right - 8 - tx;
            Gfx.Text(c, PageKit.Ellipsize(it.Name, 15, Theme.UiFace, tw), tx, r.Top + 4, 15, Theme.TextStrong);
            Gfx.Text(c, PageKit.Ellipsize(it.Sub, 12, Gfx.FaceFor(it.Sub), tw), tx, r.Top + 24, 12, Theme.TextDim, Gfx.FaceFor(it.Sub));
            if (it.Value.Length > 0)
                Gfx.Text(c, PageKit.Ellipsize(it.Value, 12, Gfx.FaceFor(it.Value), tw), tx, r.Top + 39, 12, Theme.TextSoft, Gfx.FaceFor(it.Value));
            y += ItemHeight + ItemGap;
        }
    }

    private static List<SideItem> BuildItems(SystemSnapshot s)
    {
        var list = new List<SideItem>
        {
            new(new PageRef(PageKind.Cpu), "CPU", $"{s.Cpu.Total:0}%　{s.Cpu.SpeedGHz:0.00} GHz",
                s.Cpu.PackageTemp is float t ? $"{t:0} °C" : "", Theme.PCore, s.GetHistory(HistoryKeys.CpuTotal), 100),
            new(new PageRef(PageKind.Memory), "記憶體", $"{Format.Gb(s.Memory.Total - s.Memory.Available)} / {Format.Gb(s.Memory.Total)} GB",
                $"({s.Memory.Percent:0}%)", Theme.Memory, s.GetHistory(HistoryKeys.MemoryPercent), 100),
        };
        foreach (var d in s.Disks)
        {
            string name = d.Letters.Length > 0 ? $"磁碟 {d.Index} ({d.Letters})" : $"磁碟 {d.Index}";
            string sub = s.Static.Disks?.GetValueOrDefault(d.Index)?.Type ?? "";
            list.Add(new(new PageRef(PageKind.Disk, d.Index.ToString()), name, sub, $"{d.Active:0}%", Theme.Disk, s.GetHistory(HistoryKeys.DiskActive(d.Index)), 100));
        }
        foreach (var n in s.Nics)
        {
            var recv = s.GetHistory(HistoryKeys.NicRecv(n.Key));
            var send = s.GetHistory(HistoryKeys.NicSend(n.Key));
            // 迷你圖畫收送較大者，刻度跟著整條歷史的峰值走
            float[]? both = recv is null ? send : send is null ? recv : recv.Zip(send, (a, b) => float.IsNaN(a) ? b : float.IsNaN(b) ? a : Math.Max(a, b)).ToArray();
            float peak = both?.Where(v => !float.IsNaN(v)).DefaultIfEmpty(0).Max() ?? 0;
            float max = (float)(Format.NiceMax(peak * 8, 100_000) / 8);
            list.Add(new(new PageRef(PageKind.Network, n.Key), NetworkPage.KindName(n.Kind), n.Name,
                $"送 {Format.Bits(n.SendBps)}　收 {Format.Bits(n.RecvBps)}", Theme.Network, both, max));
        }
        if (s.Npu is { } npu)
            list.Add(new(new PageRef(PageKind.Npu), "NPU 0", npu.Name, $"{npu.Usage:0}%", Theme.Npu, s.GetHistory(HistoryKeys.NpuUsage), 100));
        foreach (var g in s.Gpus)
        {
            string val = g.Temp is float gt ? $"{g.Usage:0}%　{gt:0} °C" : $"{g.Usage:0}%";
            list.Add(new(new PageRef(PageKind.Gpu, g.Index.ToString()), $"GPU {g.Index}", g.Name, val, Theme.GpuColor(g.Name), s.GetHistory(HistoryKeys.GpuUsage(g.Index)), 100));
        }
        return list;
    }

    private static SKColor AccentOf(PageRef p, SystemSnapshot s) => p.Kind switch
    {
        PageKind.Memory => Theme.Memory,
        PageKind.Disk => Theme.Disk,
        PageKind.Network => Theme.Network,
        PageKind.Npu => Theme.Npu,
        PageKind.Gpu => Theme.GpuColor(s.Gpus.FirstOrDefault(g => g.Index.ToString() == p.Id)?.Name ?? ""),
        _ => Theme.PCore,
    };

    private sealed record SideItem(PageRef Page, string Name, string Sub, string Value, SKColor Color, float[]? History, float Max);
}
