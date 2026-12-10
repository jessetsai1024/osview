using SkiaSharp;

namespace OSView.Rendering;

/// <summary>
/// 【職責】各頁共用的繪圖基本動作：文字、卡片、格線、會平滑捲動的曲線、環狀儀表。
///   只管「怎麼畫」，不知道任何系統資料的意義。
/// 【執行緒】只在繪圖執行緒（UI 執行緒，或 --dump 的主執行緒）上用；字型快取不是執行緒安全的。
/// 【設計備註】座標一律是 DIP；DPI 縮放由呼叫端在 canvas 上先 Scale 好。
/// </summary>
internal static class Gfx
{
    private static readonly Dictionary<(SKTypeface, float), SKFont> Fonts = [];
    private static readonly Dictionary<int, SKMaskFilter> Blurs = [];
    private static readonly (float Extra, float Alpha)[] GlowLayers = [(6f, 0.06f), (3.5f, 0.12f), (1.6f, 0.28f)];

    /// <summary>
    /// 【行為】取得（並快取）指定強度的高斯模糊遮罩；sigma 以 0.5 為單位取整後共用同一個物件，呼叫端不可 Dispose。
    /// 【設計備註】不要拿它畫每一影格都在移動的形狀（例如捲動中的曲線）：GPU 後端會替每個新形狀建模糊快取，記憶體會一路漲。
    /// </summary>
    public static SKMaskFilter Blur(float sigma)
    {
        int key = (int)MathF.Round(sigma * 2);
        if (!Blurs.TryGetValue(key, out var f))
        {
            f = SKMaskFilter.CreateBlur(SKBlurStyle.Normal, key / 2f);
            Blurs[key] = f;
        }
        return f;
    }

    /// <summary>【行為】取得（並快取）指定字型與大小的 SKFont；同樣的參數永遠回傳同一個物件，呼叫端不可 Dispose。</summary>
    public static SKFont Font(SKTypeface face, float size)
    {
        if (!Fonts.TryGetValue((face, size), out var f))
        {
            f = new SKFont(face, size) { Edging = SKFontEdging.SubpixelAntialias, Subpixel = true };
            Fonts[(face, size)] = f;
        }
        return f;
    }

    /// <summary>
    /// 【行為】以「字的頂端」為 y 畫一行文字，回傳寬度。face 省略時用 Theme.UiFace（可顯示中文）。
    ///   align 為 Right 時 x 是右緣，Center 時是中心。
    /// </summary>
    public static float Text(SKCanvas c, string s, float x, float yTop, float size, SKColor color, SKTypeface? face = null, SKTextAlign align = SKTextAlign.Left)
    {
        var font = Font(face ?? Theme.UiFace, size);
        using var paint = new SKPaint { Color = color, IsAntialias = true };
        float baseline = yTop - font.Metrics.Ascent;
        c.DrawText(s, x, baseline, align, font, paint);
        return font.MeasureText(s);
    }

    /// <summary>【行為】同 Text，但多畫一層同色的模糊光暈（大數字用）。</summary>
    public static float GlowText(SKCanvas c, string s, float x, float yTop, float size, SKColor color, SKColor glow, SKTypeface face, SKTextAlign align = SKTextAlign.Left)
    {
        var font = Font(face, size);
        float baseline = yTop - font.Metrics.Ascent;
        using (var g = new SKPaint { Color = glow, IsAntialias = true, MaskFilter = Gfx.Blur(size * 0.18f) })
            c.DrawText(s, x, baseline, align, font, g);
        return Text(c, s, x, yTop, size, color, face, align);
    }

    /// <summary>【行為】量文字寬度（DIP），不畫。</summary>
    public static float Measure(string s, float size, SKTypeface? face = null) => Font(face ?? Theme.UiFace, size).MeasureText(s);

    /// <summary>【行為】填一個圓角矩形。</summary>
    public static void FillRound(SKCanvas c, SKRect r, float radius, SKColor color)
    {
        using var p = new SKPaint { Color = color, IsAntialias = true };
        c.DrawRoundRect(r, radius, radius, p);
    }

    /// <summary>【行為】描一個圓角矩形的邊（線在矩形內側半像素對齊）。</summary>
    public static void StrokeRound(SKCanvas c, SKRect r, float radius, SKColor color, float width = 1)
    {
        using var p = new SKPaint { Color = color, IsAntialias = true, Style = SKPaintStyle.Stroke, StrokeWidth = width };
        var inset = r;
        inset.Inflate(-width / 2, -width / 2);
        c.DrawRoundRect(inset, radius, radius, p);
    }

    /// <summary>
    /// 【行為】畫圖表卡片：外光暈（blur 為 0 時不畫）、半透明底、邊框。光暈與邊框的強度由呼叫端依負載決定。
    /// </summary>
    public static void Card(SKCanvas c, SKRect r, float radius, SKColor border, float glowBlur = 0, SKColor glowColor = default)
    {
        if (glowBlur > 0.5f && glowColor.Alpha > 0)
        {
            // 用 Normal 模糊畫在卡片後面、再用不透明的卡片底蓋掉內側；Outer 樣式在半透明底上會從內側透出一個方框。
            // 模糊強度取 2 的倍數，讓 GPU 的模糊快取能重複使用，不會每秒換一組新形狀
            float sigma = MathF.Max(1, MathF.Round(glowBlur / 4) * 2);
            using var g = new SKPaint { Color = glowColor, IsAntialias = true, MaskFilter = Blur(sigma) };
            c.DrawRoundRect(r, radius, radius, g);
        }
        FillRound(c, r, radius, Theme.CardFill);
        StrokeRound(c, r, radius, border);
    }

    /// <summary>【行為】在矩形內畫淡格線：橫向 rows 等分、縱向 cols 等分（只畫內部線，不畫外框）。</summary>
    public static void Grid(SKCanvas c, SKRect r, int rows, int cols)
    {
        using var h = new SKPaint { Color = SKColors.White.WithAlpha(0.045f), StrokeWidth = 1 };
        using var v = new SKPaint { Color = SKColors.White.WithAlpha(0.035f), StrokeWidth = 1 };
        for (int i = 1; i < rows; i++)
        {
            float y = MathF.Round(r.Top + r.Height * i / rows) + 0.5f;
            c.DrawLine(r.Left, y, r.Right, y, h);
        }
        for (int i = 1; i < cols; i++)
        {
            float x = MathF.Round(r.Left + r.Width * i / cols) + 0.5f;
            c.DrawLine(x, r.Top, x, r.Bottom, v);
        }
    }

    /// <summary>
    /// 【行為】在矩形內畫一條時間序列（最右邊是現在、往左是較舊的取樣），可選擇漸層填色、光暈、虛線。
    ///   values 由舊到新排列，最後一格是最新一筆；長度減 2 視為矩形寬度內的取樣間隔數（見 SystemSnapshot.HistoryLength），
    ///   所以點距固定、捲動速度跟著取樣頻率走。NaN 的格子會讓曲線斷開。數值依 max 正規化，超過的截在頂端。
    ///   frac（-1～1）是曲線往左平移幾個點距，達成平滑捲動：0 時最新一點在右緣，-1 時最新一點在右緣外一格、最舊兩點剛好到左緣。
    ///   超出矩形的部分會被裁掉。
    ///   點距小於 3 DIP 時改用直線連接（點已經夠密，平滑只是多花 CPU）。
    /// </summary>
    public static void Series(SKCanvas c, SKRect r, float[]? values, float max, SKColor color, float frac, bool fill = true, bool glow = true, bool dashed = false, float width = 1.6f)
    {
        if (values is null || values.Length < 3 || max <= 0) return;
        int n = values.Length;
        float step = r.Width / (n - 2);
        bool smooth = step >= 3;
        var segments = new List<List<SKPoint>>();
        List<SKPoint>? cur = null;
        for (int i = 0; i < n; i++)
        {
            float v = values[i];
            if (float.IsNaN(v)) { cur = null; continue; }
            float x = r.Right - (n - 1 - i + frac) * step;
            float y = r.Bottom - Math.Clamp(v / max, 0, 1) * (r.Height - 2) - 1;
            if (cur is null) segments.Add(cur = []);
            cur.Add(new SKPoint(x, y));
        }

        c.Save();
        c.ClipRect(r);
        foreach (var pts in segments)
        {
            if (pts.Count < 2) continue;
            using var line = Smooth(pts, null, smooth);
            if (fill)
            {
                using var area = Smooth(pts, r.Bottom, smooth);
                using var shader = SKShader.CreateLinearGradient(
                    new SKPoint(0, r.Top), new SKPoint(0, r.Bottom),
                    [color.WithAlpha(0.42f), color.WithAlpha(0f)], null, SKShaderTileMode.Clamp);
                using var fp = new SKPaint { Shader = shader, IsAntialias = true };
                c.DrawPath(area, fp);
            }
            using var dash = dashed ? SKPathEffect.CreateDash([4, 3], 0) : null;
            if (glow)
            {
                // 光暈用三層由寬到窄的半透明描邊疊出來，不用模糊遮罩：曲線每影格都在平移，
                // 模糊遮罩會讓 GPU 後端為每一個新形狀建快取，記憶體一路漲（實測每秒約 20 MB）
                using var gp = new SKPaint { IsAntialias = true, Style = SKPaintStyle.Stroke, StrokeJoin = SKStrokeJoin.Round, StrokeCap = SKStrokeCap.Round, PathEffect = dash };
                foreach (var (extra, alpha) in GlowLayers)
                {
                    gp.StrokeWidth = width + extra;
                    gp.Color = color.WithAlpha(alpha);
                    c.DrawPath(line, gp);
                }
            }
            using var lp = new SKPaint { Color = color, IsAntialias = true, Style = SKPaintStyle.Stroke, StrokeWidth = width, StrokeJoin = SKStrokeJoin.Round, PathEffect = dash };
            c.DrawPath(line, lp);
        }
        c.Restore();
    }

    /// <summary>
    /// 【行為】畫環狀或弧形儀表：先畫整段淡色軌道，再從 startDeg 起畫 fraction（0～1）比例的亮色弧。
    ///   sweepDeg 是整條軌道的角度（360 是完整圓環，270 是溫度計式的弧）。
    /// </summary>
    public static void Ring(SKCanvas c, SKPoint center, float radius, float stroke, float fraction, SKColor color, float startDeg = -90, float sweepDeg = 360, bool glow = true)
    {
        var oval = new SKRect(center.X - radius, center.Y - radius, center.X + radius, center.Y + radius);
        using (var track = new SKPaint { Color = SKColors.White.WithAlpha(0.07f), IsAntialias = true, Style = SKPaintStyle.Stroke, StrokeWidth = stroke, StrokeCap = sweepDeg < 360 ? SKStrokeCap.Round : SKStrokeCap.Butt })
        using (var path = Arc(oval, startDeg, sweepDeg))
            c.DrawPath(path, track);
        float sweep = sweepDeg * Math.Clamp(fraction, 0, 1);
        if (sweep < 0.5f) return;
        using var arc = Arc(oval, startDeg, sweep);
        if (glow)
        {
            using var g = new SKPaint { Color = color.WithAlpha(0.8f), IsAntialias = true, Style = SKPaintStyle.Stroke, StrokeWidth = stroke, StrokeCap = SKStrokeCap.Round, MaskFilter = Gfx.Blur(5) };
            c.DrawPath(arc, g);
        }
        using var p = new SKPaint { Color = color, IsAntialias = true, Style = SKPaintStyle.Stroke, StrokeWidth = stroke, StrokeCap = SKStrokeCap.Round };
        c.DrawPath(arc, p);
    }

    /// <summary>【行為】畫圖例用的發光小方塊（size × size），左上角在 (x, y)。</summary>
    public static void Chip(SKCanvas c, float x, float y, SKColor color, float size = 10)
    {
        var r = new SKRect(x, y, x + size, y + size);
        using (var g = new SKPaint { Color = color.WithAlpha(0.9f), IsAntialias = true, MaskFilter = Gfx.Blur(3) })
            c.DrawRoundRect(r, 3, 3, g);
        FillRound(c, r, 3, color);
    }

    /// <summary>
    /// 【行為】畫一個「標籤 + 大數字」的統計欄位：上面是 12 號淡色標籤，下面是等寬大數字；回傳佔用的高度。
    ///   valueFace 省略時用 Theme.MonoBold；值含中文時呼叫端要傳 Theme.UiBold。
    /// </summary>
    public static float Stat(SKCanvas c, float x, float y, string label, string value, float valueSize = 26, SKColor? valueColor = null, SKTypeface? valueFace = null, SKColor? glow = null)
    {
        Text(c, label, x, y, 12, Theme.TextDim);
        var color = valueColor ?? Theme.Text;
        if (glow is SKColor gc)
            GlowText(c, value, x, y + 20, valueSize, color, gc, valueFace ?? Theme.MonoBold);
        else
            Text(c, value, x, y + 20, valueSize, color, valueFace ?? Theme.MonoBold);
        return 20 + valueSize * 1.25f;
    }

    /// <summary>
    /// 【行為】畫右下角那種規格表：半透明圓角框，左欄標籤、右欄值，回傳框的矩形。
    ///   right 是框的右緣，框依內容自動決定寬度；top 是框的上緣。
    /// </summary>
    public static SKRect SpecTable(SKCanvas c, float right, float top, IReadOnlyList<(string Key, string Value)> rows)
    {
        const float size = 13, rowH = 21, padX = 18, padY = 14, gap = 18;
        float keyW = rows.Count == 0 ? 0 : rows.Max(r => Measure(r.Key, size));
        float valW = rows.Count == 0 ? 0 : rows.Max(r => Measure(r.Value, size, FaceFor(r.Value)));
        float w = padX * 2 + keyW + gap + valW;
        float h = padY * 2 + rows.Count * rowH - 4;
        var box = new SKRect(right - w, top, right, top + h);
        FillRound(c, box, 12, SKColors.White.WithAlpha(0.03f));
        StrokeRound(c, box, 12, SKColors.White.WithAlpha(0.06f));
        float y = top + padY;
        foreach (var (k, v) in rows)
        {
            Text(c, k, box.Left + padX, y, size, Theme.TextDim);
            Text(c, v, box.Left + padX + keyW + gap, y, size, Theme.Text, FaceFor(v));
            y += rowH;
        }
        return box;
    }

    /// <summary>【行為】字串只含 ASCII 時回傳等寬字型，否則回傳可顯示中文的介面字型。</summary>
    public static SKTypeface FaceFor(string s, bool bold = false)
    {
        foreach (char ch in s)
            if (ch > 0x7E && ch != '°' && ch != '—' && ch != '×') return bold ? Theme.UiBold : Theme.UiFace;
        return bold ? Theme.MonoBold : Theme.MonoFace;
    }

    private static SKPath Arc(SKRect oval, float startDeg, float sweepDeg)
    {
        using var b = new SKPathBuilder();
        b.AddArc(oval, startDeg, sweepDeg);
        return b.Detach();
    }

    private static SKPath Smooth(List<SKPoint> p, float? closeToY, bool smooth)
    {
        // Catmull-Rom 轉三次貝茲，讓折線變成平滑曲線；closeToY 有值時往下封口成填色區域；smooth 為 false 時直接連直線
        using var path = new SKPathBuilder();
        path.MoveTo(p[0]);
        for (int i = 0; i < p.Count - 1; i++)
        {
            if (!smooth)
            {
                path.LineTo(p[i + 1]);
                continue;
            }
            var a = p[Math.Max(i - 1, 0)];
            var b = p[i];
            var d = p[i + 1];
            var e = p[Math.Min(i + 2, p.Count - 1)];
            // 控制點的 y 夾在這一段兩端之間，曲線就不會在尖峰後衝過底線或頂線
            float lo = Math.Min(b.Y, d.Y), hi = Math.Max(b.Y, d.Y);
            path.CubicTo(
                b.X + (d.X - a.X) / 6, Math.Clamp(b.Y + (d.Y - a.Y) / 6, lo, hi),
                d.X - (e.X - b.X) / 6, Math.Clamp(d.Y - (e.Y - b.Y) / 6, lo, hi),
                d.X, d.Y);
        }
        if (closeToY is float bottom)
        {
            path.LineTo(p[^1].X, bottom);
            path.LineTo(p[0].X, bottom);
            path.Close();
        }
        return path.Detach();
    }
}

#region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 曲線光暈曾用模糊遮罩（MaskFilter blur），在 GL 後端每影格的新形狀都會進 GRContext 快取，
//   實測快取項目每秒增加約 900、私有記憶體每秒漲 20～40 MB。改成三層半透明描邊後持平。別改回模糊。
//   量法：OSView.exe 開 3 分鐘看私有記憶體是否持平（腳本思路：每 30 秒記一次 PrivateMemorySize64）。
// 2026-12-10 Catmull-Rom 在尖峰後會衝出底線；控制點 y 夾在每段兩端之間（單調）就不會。
// 2026-12-10 SkiaSharp 4 的可變 SKPath（MoveTo/LineTo…）已標過時，路徑一律用 SKPathBuilder 建再 Detach。
#endregion
