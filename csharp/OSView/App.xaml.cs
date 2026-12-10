using System.Windows;
using OSView.Diagnostics;

namespace OSView;

/// <summary>
/// 【職責】程式進入點：依命令列決定要開主視窗，還是跑診斷模式後直接結束。
///   --probe [檔案]：把所有資料來源的原始讀值寫成文字檔（預設 probe.txt，放在目前目錄）。
///   --dump [資料夾] [秒數] [倍率] [寬] [高]：取樣幾秒後把每一頁畫成 PNG（預設 dump、8 秒、1 倍、1280 × 760 DIP）。
///   --software：主視窗改用 CPU 繪圖（SKElement），給 OpenGL 有問題的電腦用。
/// </summary>
public partial class App : Application
{
    /// <summary>
    /// 【行為】先把行程優先權設為「高於標準」（AboveNormal），CPU 滿載時畫面與取樣才不會被一般程式擠到 lag；
    ///   設定失敗時維持原優先權繼續執行。接著解析命令列；診斷模式跑完即關閉程式
    ///   （結束碼 0，失敗時 1，錯誤訊息寫到 osview-error.txt），否則顯示主視窗。
    /// </summary>
    protected override void OnStartup(StartupEventArgs e)
    {
        try
        {
            System.Diagnostics.Process.GetCurrentProcess().PriorityClass = System.Diagnostics.ProcessPriorityClass.AboveNormal;
        }
        catch
        {
            // 調不了優先權（例如被群組原則限制）也照常執行
        }
        base.OnStartup(e);
        string[] args = e.Args;
        string mode = args.Length > 0 ? args[0] : "";
        if (mode is "--probe" or "--dump")
        {
            int code = 0;
            try
            {
                if (mode == "--probe")
                    Probe.Run(args.Length > 1 ? args[1] : "probe.txt");
                else
                    Dump.Run(
                        args.Length > 1 ? args[1] : "dump",
                        args.Length > 2 && int.TryParse(args[2], out int sec) ? sec : 8,
                        args.Length > 4 && float.TryParse(args[4], out float w) ? w : 1280,
                        args.Length > 5 && float.TryParse(args[5], out float h) ? h : 760,
                        args.Length > 3 && float.TryParse(args[3], out float sc) ? sc : 1);
            }
            catch (Exception ex)
            {
                System.IO.File.WriteAllText("osview-error.txt", ex.ToString());
                code = 1;
            }
            Shutdown(code);
            return;
        }

        MainWindow = new MainWindow(software: args.Contains("--software"));
        MainWindow.Show();
    }
}
