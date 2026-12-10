using SkiaSharp;

namespace OSView.Rendering;

/// <summary>
/// 【職責】各頁共用的版面零件：頁首（大標＋右側副標）、帶標題列的圖表卡片、截斷過長文字。
///   比 Gfx 高一層：知道 mockup 的版面慣例（字級、間距），但仍不知道系統資料的意義。
/// </summary>
internal static class PageKit
{
    /// <summary>頁首高度（大標一行）加上和下一塊之間的間距。</summary>
    public const float HeaderHeight = 60;

    /// <summary>
    /// 【行為】在 area 頂端畫頁首：左邊 38 號粗體大標，右邊 17 號副標（靠右、過長會截斷），回傳下一塊內容的 y。
    /// </summary>
    public static float Header(SKCanvas c, SKRect area, string title, string subtitle)
    {
        float titleW = Gfx.Text(c, title, area.Left, area.Top, 38, Theme.Text, Theme.UiBold);
        float maxSub = area.Width - titleW - 40;
        string sub = Ellipsize(subtitle, 17, Gfx.FaceFor(subtitle), maxSub);
        // 副標與大標底部對齊
        Gfx.Text(c, sub, area.Right, area.Top + 20, 17, Theme.TextSoft, Gfx.FaceFor(sub), SKTextAlign.Right);
        return area.Top + HeaderHeight;
    }

    /// <summary>
    /// 【行為】畫圖表上方的標題列（左標題、右側刻度字樣，12 號淡色），回傳圖表本體應從哪個 y 開始。
    /// </summary>
    public static float LabelRow(SKCanvas c, float left, float right, float y, string label, string rightText)
    {
        Gfx.Text(c, label, left, y, 12, Theme.TextDim);
        if (rightText.Length > 0)
            Gfx.Text(c, rightText, right, y, 12, Theme.TextDim, Gfx.FaceFor(rightText), SKTextAlign.Right);
        return y + 22;
    }

    /// <summary>
    /// 【行為】畫一張圖表卡片（底、邊框、外光暈與格線），回傳曲線該畫的內框矩形。
    ///   intensity（0～1）決定邊框亮度與光暈大小，通常傳目前負載的比例。
    /// </summary>
    public static SKRect ChartCard(SKCanvas c, SKRect r, SKColor color, float intensity, int gridRows = 4, int gridCols = 10, float radius = 10)
    {
        intensity = Math.Clamp(intensity, 0, 1);
        Gfx.Card(c, r, radius, color.WithAlpha(0.25f + intensity * 0.5f), 10 + intensity * 26, color.WithAlpha(0.10f + intensity * 0.35f));
        var inner = r;
        inner.Inflate(-1, -1);
        Gfx.Grid(c, inner, gridRows, gridCols);
        return inner;
    }

    /// <summary>
    /// 【行為】畫一段圖例：發光小方塊加文字，回傳下一段圖例應從哪個 x 開始。
    /// </summary>
    public static float Legend(SKCanvas c, float x, float y, SKColor color, string text, float size = 12)
    {
        Gfx.Chip(c, x, y + 3, color);
        float w = Gfx.Text(c, text, x + 16, y, size, Theme.TextSoft, Gfx.FaceFor(text));
        return x + 16 + w + 20;
    }

    /// <summary>
    /// 【行為】文字超過 maxWidth 時從尾巴截斷並補「…」；放得下就原樣回傳。
    /// </summary>
    public static string Ellipsize(string s, float size, SKTypeface face, float maxWidth)
    {
        if (maxWidth <= 0) return "";
        if (Gfx.Measure(s, size, face) <= maxWidth) return s;
        // 「…」不在等寬字型的保證字集裡，所以截斷後一律用介面字型量
        for (int len = s.Length - 1; len > 0; len--)
        {
            string t = s[..len].TrimEnd() + "…";
            if (Gfx.Measure(t, size, face) <= maxWidth) return t;
        }
        return "…";
    }

    /// <summary>
    /// 【行為】在一列裡由左到右均分放幾個 Stat 欄位（標籤＋大數字），每格寬 width / 欄數。
    ///   items 超過 columns 時自動換列，列高 rowHeight。
    ///   欄寬不夠時整組一起縮小數字字級（最小 15），讓所有數字維持同樣大小；縮到最小仍放不下才截斷。
    /// </summary>
    public static void StatGrid(SKCanvas c, float left, float top, float width, int columns, float rowHeight, IReadOnlyList<StatItem> items, float valueSize = 26)
    {
        float colW = width / columns;
        float room = colW - 12;
        float size = valueSize;
        foreach (var it in items)
        {
            float w = Gfx.Measure(it.Value, valueSize, Gfx.FaceFor(it.Value, true));
            if (w > room) size = Math.Min(size, valueSize * room / w);
        }
        size = Math.Max(15, MathF.Floor(size));
        for (int i = 0; i < items.Count; i++)
        {
            var it = items[i];
            float x = left + (i % columns) * colW;
            float y = top + (i / columns) * rowHeight;
            string v = Ellipsize(it.Value, size, Gfx.FaceFor(it.Value, true), room);
            Gfx.Stat(c, x, y, it.Label, v, size, it.Color, Gfx.FaceFor(it.Value, true), it.Glow);
        }
    }
}

/// <summary>統計欄位：標籤、值、值的顏色（null 用預設文字色）、要不要發光（null 不發光）。</summary>
internal sealed record StatItem(string Label, string Value, SKColor? Color = null, SKColor? Glow = null);
