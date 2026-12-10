using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using Microsoft.Win32.SafeHandles;
using OSView.Rendering;
using OSView.Sampling;
using SkiaSharp;
using SkiaSharp.Views.Desktop;
using SkiaSharp.Views.WPF;

namespace OSView;

/// <summary>
/// 【職責】主視窗：自訂的深色標題列，加上一塊整面交給 Skia 畫的內容區（側欄與各頁都在裡面）。
///   負責建立取樣器、驅動每一影格重畫、把滑鼠與鍵盤轉給 Dashboard。
/// 【生命週期】App 啟動時建一個；關閉時停止取樣並釋放 GPU 資源。
/// 【設計備註】預設用 SKGLElement（OpenGL，在 GPU 上畫）；建立失敗或指定 --software 時退回 SKElement（CPU 繪圖）。
///   內容區沒有用 WPF 控制項排版，因為 18 張每影格重畫的發光圖表在 WPF 視覺樹裡太重。
/// </summary>
public partial class MainWindow : Window
{
    private readonly AppSettings _settings = AppSettings.Load();
    private readonly SystemSampler _sampler;
    private readonly Dashboard _dashboard = new();
    private readonly FrameworkElement _canvas;
    private const int TargetFps = 60;
    private const long GpuCacheBytes = 48L * 1024 * 1024;
    private readonly System.Diagnostics.Stopwatch _frameClock = System.Diagnostics.Stopwatch.StartNew();
    private double _nextFrame;
    private bool _cacheLimited;

    /// <summary>
    /// 【行為】建立視窗與繪圖區，依上次存的設定啟動取樣；software 為 true 時直接用 CPU 繪圖。
    ///   標題列的「更新頻率」按鈕切換取樣頻率、「曲線速度」按鈕切換曲線前進速度，都立即生效並存回設定檔。
    /// </summary>
    public MainWindow(bool software = false)
    {
        InitializeComponent();
        _sampler = new SystemSampler(_settings.SamplesPerSecond);
        BuildRateButtons();
        _canvas = CreateCanvas(software);
        Host.Child = _canvas;

        _canvas.MouseMove += (_, e) => _dashboard.SetHover(ToSk(e.GetPosition(_canvas)));
        _canvas.MouseLeave += (_, _) => _dashboard.SetHover(null);
        _canvas.MouseLeftButtonDown += (_, e) =>
        {
            Host.Focus();
            if (_dashboard.HitTest(ToSk(e.GetPosition(_canvas))) is { } page) _dashboard.Selected = page;
        };
        PreviewKeyDown += OnKey;
        StateChanged += (_, _) => OnStateChanged();
        SourceInitialized += (_, _) => ApplyDwmStyle();
        Closed += (_, _) =>
        {
            CompositionTarget.Rendering -= OnFrame;
            _sampler.Dispose();
            (_canvas as IDisposable)?.Dispose();
        };

        UpdateTempHint();
        _sampler.Start();
        CompositionTarget.Rendering += OnFrame;
    }

    private void BuildRateButtons()
    {
        BuildChips(RateButtons, "Rate", SystemSnapshot.AllowedRates, _settings.SamplesPerSecond, r => $"每秒取樣 {r} 次", rate =>
        {
            _sampler.SamplesPerSecond = rate;
            _settings.SamplesPerSecond = rate;
            _settings.Save();
        });
        _dashboard.Speed = _settings.CurveSpeed;
        BuildChips(SpeedButtons, "Speed", SystemSnapshot.AllowedSpeeds, _settings.CurveSpeed,
            v => $"曲線涵蓋過去 {Format.Window(SystemSnapshot.WindowSecondsFor(v))}", speed =>
            {
                _dashboard.Speed = speed;
                _settings.CurveSpeed = speed;
                _settings.Save();
            });
    }

    private void BuildChips(System.Windows.Controls.Panel panel, string group, int[] values, int current, Func<int, string> tip, Action<int> picked)
    {
        foreach (int v in values)
        {
            var b = new System.Windows.Controls.RadioButton
            {
                Content = v.ToString(),
                GroupName = group,
                Style = (Style)FindResource("RateChip"),
                IsChecked = v == current,
                ToolTip = tip(v),
            };
            b.Checked += (_, _) => picked(v);
            panel.Children.Add(b);
        }
    }

    private FrameworkElement CreateCanvas(bool software)
    {
        if (!software)
        {
            try
            {
                var e = new SKGLElement();
                e.PaintSurface += (_, a) => Paint(a.Surface.Canvas, a.Info.Width, a.Info.Height);
                return e;
            }
            catch
            {
                // OpenGL 不可用就退回 CPU 繪圖
            }
        }
        var s = new SKElement();
        s.PaintSurface += (_, a) => Paint(a.Surface.Canvas, a.Info.Width, a.Info.Height);
        return s;
    }

    private void Paint(SKCanvas canvas, int pixelWidth, int pixelHeight)
    {
        if (!_cacheLimited && _canvas is SKGLElement { GRContext: { } gr })
        {
            gr.SetResourceCacheLimit(GpuCacheBytes);
            _cacheLimited = true;
        }
        double dpi = VisualTreeHelper.GetDpi(_canvas).DpiScaleX;
        canvas.Save();
        canvas.Scale((float)dpi);
        _dashboard.Draw(canvas, new SKSize((float)(pixelWidth / dpi), (float)(pixelHeight / dpi)), _sampler.Latest, DateTime.Now);
        canvas.Restore();
    }

    private void OnFrame(object? sender, EventArgs e)
    {
        if (WindowState == WindowState.Minimized) return;
        // CompositionTarget.Rendering 跟著螢幕更新率觸發；依排程節流到 TargetFps，
        // 高更新率螢幕（例如 144 Hz）上也維持平均 60 fps，留四分之一格的餘裕吸收 vsync 抖動
        const double period = 1000.0 / TargetFps;
        double now = _frameClock.Elapsed.TotalMilliseconds;
        if (now < _nextFrame - period * 0.25) return;
        _nextFrame = now - _nextFrame > period ? now + period : _nextFrame + period;
        _canvas.InvalidateVisual();
    }

    private void OnKey(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Down) { _dashboard.Step(1); e.Handled = true; }
        else if (e.Key == Key.Up) { _dashboard.Step(-1); e.Handled = true; }
    }

    private static SKPoint ToSk(Point p) => new((float)p.X, (float)p.Y);

    private void OnMinimize(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;

    private void OnMaximize(object sender, RoutedEventArgs e) =>
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private void OnClose(object sender, RoutedEventArgs e) => Close();

    private void OnStateChanged()
    {
        // WindowChrome 最大化時視窗會超出螢幕一圈調整框的寬度，用邊距補回來
        Root.Margin = WindowState == WindowState.Maximized ? SystemParameters.WindowResizeBorderThickness : new Thickness(0);
        MaxIcon.Data = Geometry.Parse(WindowState == WindowState.Maximized
            ? "M2.5,0.5 L9.5,0.5 L9.5,7.5 M0.5,2.5 L7.5,2.5 L7.5,9.5 L0.5,9.5 Z"
            : "M0.5,0.5 L9.5,0.5 L9.5,9.5 L0.5,9.5 Z");
    }

    private void UpdateTempHint()
    {
        bool admin = new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator);
        string? hint = !admin ? "CPU 溫度需要以系統管理員身分執行"
            : !PawnIoInstalled() ? "CPU 溫度需要安裝 PawnIO 驅動程式"
            : null;
        TempHint.Text = hint ?? "";
        TempHint.Visibility = hint is null ? Visibility.Collapsed : Visibility.Visible;
    }

    private static bool PawnIoInstalled()
    {
        // LibreHardwareMonitor 讀 MSR 走的就是這個裝置；打不開代表驅動沒裝或沒載入
        using var h = CreateFileW(@"\\?\GLOBALROOT\Device\PawnIO", 0xC0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
        return !h.IsInvalid;
    }

    private void ApplyDwmStyle()
    {
        var hwnd = new WindowInteropHelper(this).Handle;
        int dark = 1, round = 2, border = 0x00332619; // COLORREF 是 0x00BBGGRR，這是 #192633
        DwmSetWindowAttribute(hwnd, 20, ref dark, sizeof(int));   // DWMWA_USE_IMMERSIVE_DARK_MODE
        DwmSetWindowAttribute(hwnd, 33, ref round, sizeof(int));  // DWMWA_WINDOW_CORNER_PREFERENCE = 圓角
        DwmSetWindowAttribute(hwnd, 34, ref border, sizeof(int)); // DWMWA_BORDER_COLOR
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
}

#region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 Debug 組態用 app.debug.manifest（asInvoker），Release 用 app.manifest（requireAdministrator）。
//   在未提權的終端機裡啟動 Release 版會失敗（錯誤 740），測試請用 Debug 或 --dump。
// 2026-12-10 SKGLElement（4.159）不會自己持續重畫，一定要每影格 InvalidateVisual，否則畫面停住。
// 2026-12-10 實測（本機 1280×840、CPU 頁、畫面 30 fps、當時曲線固定 60 秒寬）：取樣 1/2/5/10/20/30 次/秒
//   約佔 6/5/11/18/30/41% 單核。改成固定 300 點、加 DisplaySmoother 後只在機器整體負載 77% 時量過（1/5/30 次/秒
//   約 11/21/73%），不能直接比，要在閒置時重量。
// 2026-12-10 Jesse 指定畫面一律 60 fps（不論取樣頻率，畫的是上一個取樣週期的內插）。閒置機器上 5 次/秒、75 點時實測：
//   穩定 60.0 fps、每格畫圖約 1.9 ms、最長間隔約 20 ms、約 52% 單核；啟動前約 15 秒在載 WMI/LHM，偶爾掉 2～3 格。
//   節流用排程（_nextFrame 累加），不是「距上一格幾毫秒」，高更新率螢幕上才會平均 60 而不是 72。
//   量法：在 Paint 裡數格數與相鄰兩格間隔，每 5 秒寫一行到檔案（已移除，要量再加）。
//   軟體繪圖（--software）約 56% 單核（1 次/秒時），所以預設走 GL。NPU 頁浸泡 10 分鐘私有記憶體持平約 291 MB。
// 2026-12-10 畫面鎖定時 PrintWindow 只拿到全黑、CompositionTarget 也會降頻；自動化測試請在未鎖定時跑，
//   點標題列按鈕用 UI Automation（依名稱找 RadioButton 再 SelectionItemPattern.Select），PostMessage 座標猜不準。
#endregion
