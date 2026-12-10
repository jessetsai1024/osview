using System.IO;
using OSView.Rendering;
using OSView.Sampling;
using SkiaSharp;

namespace OSView.Diagnostics;

/// <summary>
/// 【職責】不開視窗，用真實資料把每一頁畫成 PNG，給開發時檢查版面用；由 OSView.exe --dump 觸發。
/// </summary>
internal static class Dump
{
    /// <summary>
    /// 【行為】先取樣 seconds 秒（讓曲線有內容），再把側欄上的每一頁各畫一張 width × height（DIP）、scale 倍率的 PNG
    ///   到 directory（不存在會建立），檔名依頁面種類與編號。同名檔案會覆寫。
    /// </summary>
    public static void Run(string directory, int seconds, float width = 1280, float height = 760, float scale = 1)
    {
        Directory.CreateDirectory(directory);
        using var sampler = new SystemSampler();
        sampler.LoadEverythingNow();
        SystemSnapshot snap = sampler.SampleOnce();
        int rate = snap.SamplesPerSecond;
        for (int i = 1; i < seconds * rate; i++)
        {
            Thread.Sleep(1000 / rate);
            snap = sampler.SampleOnce();
        }

        var pages = new List<PageRef> { new(PageKind.Cpu), new(PageKind.Memory) };
        pages.AddRange(snap.Disks.Select(d => new PageRef(PageKind.Disk, d.Index.ToString())));
        pages.AddRange(snap.Nics.Select(n => new PageRef(PageKind.Network, n.Key)));
        if (snap.Npu is not null) pages.Add(new PageRef(PageKind.Npu));
        pages.AddRange(snap.Gpus.Select(g => new PageRef(PageKind.Gpu, g.Index.ToString())));

        var dash = new Dashboard();
        var info = new SKImageInfo((int)(width * scale), (int)(height * scale), SKColorType.Bgra8888, SKAlphaType.Premul);
        int n = 0;
        foreach (var page in pages)
        {
            dash.Selected = page;
            using var surface = SKSurface.Create(info);
            surface.Canvas.Scale(scale);
            dash.Draw(surface.Canvas, new SKSize(width, height), snap, snap.Time);
            using var image = surface.Snapshot();
            using var data = image.Encode(SKEncodedImageFormat.Png, 100);
            string id = string.Concat((page.Id.Length > 6 ? (n++).ToString() : page.Id).Where(char.IsLetterOrDigit));
            using var fs = File.Create(Path.Combine(directory, $"{page.Kind}{id}.png"));
            data.SaveTo(fs);
        }
    }
}
