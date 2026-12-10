using System.IO;
using System.Text.Json;
using OSView.Sampling;

namespace OSView;

/// <summary>
/// 【職責】使用者設定（取樣頻率、曲線前進速度），存在 %LOCALAPPDATA%\OSView\settings.json。
/// 【生命週期】主視窗啟動時 Load 一次；使用者改設定時改屬性再 Save。
/// 【設計備註】讀寫失敗一律退回預設值、不丟例外：設定檔壞掉不該讓監看程式開不起來。
/// </summary>
internal sealed class AppSettings
{
    private static readonly string FilePath = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "OSView", "settings.json");

    /// <summary>取樣頻率（每秒次數）；不在 SystemSnapshot.AllowedRates 裡的值會在 Load 時改回預設值。</summary>
    public int SamplesPerSecond { get; set; } = SystemSnapshot.DefaultRate;

    /// <summary>曲線前進速度（倍數）；不在 SystemSnapshot.AllowedSpeeds 裡的值（含舊設定檔沒有這欄）會在 Load 時改回預設值。</summary>
    public int CurveSpeed { get; set; } = SystemSnapshot.DefaultSpeed;

    /// <summary>
    /// 【行為】讀設定檔；檔案不存在、格式錯誤或值不合法時，對應欄位用預設值。不丟例外。
    /// </summary>
    public static AppSettings Load()
    {
        try
        {
            if (File.Exists(FilePath) && JsonSerializer.Deserialize<AppSettings>(File.ReadAllText(FilePath)) is { } s)
            {
                if (!SystemSnapshot.AllowedRates.Contains(s.SamplesPerSecond)) s.SamplesPerSecond = SystemSnapshot.DefaultRate;
                if (!SystemSnapshot.AllowedSpeeds.Contains(s.CurveSpeed)) s.CurveSpeed = SystemSnapshot.DefaultSpeed;
                return s;
            }
        }
        catch
        {
            // 壞掉的設定檔當作沒有
        }
        return new AppSettings();
    }

    /// <summary>【行為】把目前的值寫回設定檔（資料夾不存在會建立）；寫入失敗時靜默放棄。</summary>
    public void Save()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
            File.WriteAllText(FilePath, JsonSerializer.Serialize(this, new JsonSerializerOptions { WriteIndented = true }));
        }
        catch
        {
            // 存不了下次就用預設值，不影響目前執行
        }
    }
}
