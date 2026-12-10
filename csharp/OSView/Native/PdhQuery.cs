using System.Runtime.InteropServices;
using static OSView.Native.NativeMethods;

namespace OSView.Native;

/// <summary>
/// 【職責】包一個 PDH 查詢：加英文路徑的計數器、一次收集、再逐一讀值。
/// 【生命週期】由取樣端建立並持有；Dispose 之後不可再 Add 或 Collect。
/// 【執行緒】不是執行緒安全的；同一顆查詢只能在一條執行緒上用（OSView 裡是取樣執行緒）。
/// 【設計備註】一律用 PdhAddEnglishCounterW，因為這台 Windows 是中文語系，在地化的計數器路徑會對不上。
///   速率類計數器（每秒位元組、使用率）至少要兩次 Collect 才有值；第一次讀會拿到無效狀態，會被略過。
/// </summary>
internal sealed class PdhQuery : IDisposable
{
    private IntPtr _query;

    /// <summary>
    /// 【行為】開啟一個空的 PDH 查詢。
    /// 【會 throw】PDH 開啟失敗時丟 InvalidOperationException。
    /// </summary>
    public PdhQuery()
    {
        uint rc = PdhOpenQueryW(null, IntPtr.Zero, out _query);
        if (rc != ERROR_SUCCESS)
            throw new InvalidOperationException($"PdhOpenQuery 失敗：0x{rc:X8}");
    }

    /// <summary>
    /// 【何時能呼叫】Dispose 之前。
    /// 【行為】以英文路徑加入一個計數器（可含 (*) 萬用字元），回傳之後讀值用的 PdhCounter。
    ///   路徑在這台電腦不存在時回傳 null，不丟例外，讓呼叫端把該項資料當成「不支援」。
    /// </summary>
    public PdhCounter? TryAdd(string englishPath)
    {
        uint rc = PdhAddEnglishCounterW(_query, englishPath, IntPtr.Zero, out IntPtr counter);
        return rc == ERROR_SUCCESS ? new PdhCounter(counter, englishPath) : null;
    }

    /// <summary>
    /// 【何時能呼叫】Dispose 之前。
    /// 【行為】收集一筆資料；成功回傳 true。之後各 PdhCounter 讀到的就是這一筆。
    /// </summary>
    public bool Collect() => PdhCollectQueryData(_query) == ERROR_SUCCESS;

    /// <summary>【行為】關閉查詢；重複呼叫無害。</summary>
    public void Dispose()
    {
        if (_query != IntPtr.Zero)
        {
            PdhCloseQuery(_query);
            _query = IntPtr.Zero;
        }
    }
}

/// <summary>
/// 【職責】PdhQuery 裡的一個計數器；負責把最近一次 Collect 的值讀出來。
/// 【生命週期】由 PdhQuery.TryAdd 建立，跟著所屬查詢一起失效。
/// </summary>
internal sealed class PdhCounter
{
    private readonly IntPtr _handle;
    private IntPtr _buffer = IntPtr.Zero;
    private uint _bufferSize;

    internal PdhCounter(IntPtr handle, string path)
    {
        _handle = handle;
        Path = path;
    }

    /// <summary>加入時用的英文路徑，除錯與探測輸出用。</summary>
    public string Path { get; }

    /// <summary>
    /// 【何時能呼叫】所屬 PdhQuery 至少 Collect 過一次之後。
    /// 【行為】讀萬用字元計數器展開後的每個執行個體，回傳（執行個體名稱, 值）清單；
    ///   狀態無效的執行個體（例如速率計數器的第一筆）不列入。讀取失敗回傳空清單。
    /// </summary>
    public List<(string Instance, double Value)> ReadArray(bool noCap100 = false)
    {
        var result = new List<(string, double)>();
        uint format = PDH_FMT_DOUBLE | (noCap100 ? PDH_FMT_NOCAP100 : 0);
        uint size = _bufferSize;
        uint rc = PdhGetFormattedCounterArrayW(_handle, format, ref size, out uint count, _buffer);
        if (rc == PDH_MORE_DATA)
        {
            if (_buffer != IntPtr.Zero) Marshal.FreeHGlobal(_buffer);
            // 執行個體數會變動（GPU Engine 以行程為單位），多留一些空間減少重配
            _bufferSize = size + size / 2 + 1024;
            _buffer = Marshal.AllocHGlobal((int)_bufferSize);
            size = _bufferSize;
            rc = PdhGetFormattedCounterArrayW(_handle, format, ref size, out count, _buffer);
        }
        if (rc != ERROR_SUCCESS) return result;

        // PDH_FMT_COUNTERVALUE_ITEM_W（x64）：szName 指標 8 位元組 + CStatus 4 + 補齊 4 + 值 8 = 24
        const int itemSize = 24;
        for (int i = 0; i < count; i++)
        {
            IntPtr item = _buffer + i * itemSize;
            uint status = (uint)Marshal.ReadInt32(item, 8);
            if (status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA) continue;
            string name = Marshal.PtrToStringUni(Marshal.ReadIntPtr(item)) ?? "";
            double value = BitConverter.Int64BitsToDouble(Marshal.ReadInt64(item, 16));
            result.Add((name, value));
        }
        return result;
    }

    /// <summary>
    /// 【何時能呼叫】所屬 PdhQuery 至少 Collect 過一次之後（速率計數器要兩次）。
    /// 【行為】讀單一（非萬用字元）計數器的值；狀態無效或讀取失敗回傳 null。
    /// </summary>
    public double? ReadSingle(bool noCap100 = false)
    {
        uint format = PDH_FMT_DOUBLE | (noCap100 ? PDH_FMT_NOCAP100 : 0);
        uint rc = PdhGetFormattedCounterValue(_handle, format, out _, out PDH_FMT_COUNTERVALUE v);
        if (rc != ERROR_SUCCESS) return null;
        if (v.CStatus != PDH_CSTATUS_VALID_DATA && v.CStatus != PDH_CSTATUS_NEW_DATA) return null;
        return v.DoubleValue;
    }
}

#region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 PdhCounter 的緩衝區沒有在 PdhQuery.Dispose 時釋放（程式生命週期只建一次查詢，刻意省略）；
//   若改成會反覆建查詢，要補上釋放，不然會漏記憶體。
#endregion
