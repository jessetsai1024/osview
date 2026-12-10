using System.Runtime.InteropServices;

namespace OSView.Native;

/// <summary>
/// 【職責】集中宣告 OSView 用到的 Win32 API（kernel32、pdh），只做 P/Invoke 宣告與結構定義，不含任何邏輯。
/// 【設計備註】結構多半用位移手動解析（見 CpuTopology），這裡只放固定大小、可直接 marshal 的結構。
/// </summary>
internal static class NativeMethods
{
    /// <summary>PDH 呼叫成功。</summary>
    public const uint ERROR_SUCCESS = 0;

    /// <summary>PdhGetFormattedCounterArray 的緩衝區太小，需要以回傳的大小重叫一次。</summary>
    public const uint PDH_MORE_DATA = 0x800007D2;

    /// <summary>計數器值有效。</summary>
    public const uint PDH_CSTATUS_VALID_DATA = 0;

    /// <summary>計數器值有效，且是這次收集才出現的新資料。</summary>
    public const uint PDH_CSTATUS_NEW_DATA = 1;

    /// <summary>格式化成 double。</summary>
    public const uint PDH_FMT_DOUBLE = 0x00000200;

    /// <summary>百分比類計數器不要截在 100（% Processor Utility 會超過 100）。</summary>
    public const uint PDH_FMT_NOCAP100 = 0x00008000;

    /// <summary>GetLogicalProcessorInformationEx 的關係種類：實體核心。</summary>
    public const int RelationProcessorCore = 0;

    /// <summary>GetLogicalProcessorInformationEx 的關係種類：快取。</summary>
    public const int RelationCache = 2;

    /// <summary>GetLogicalProcessorInformationEx 的關係種類：處理器插槽（封裝）。</summary>
    public const int RelationProcessorPackage = 3;

    /// <summary>IsProcessorFeaturePresent：韌體已啟用虛擬化。</summary>
    public const uint PF_VIRT_FIRMWARE_ENABLED = 21;

    /// <summary>GlobalMemoryStatusEx 的輸出結構；呼叫前必須把 Length 設成結構大小。</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct MEMORYSTATUSEX
    {
        /// <summary>結構大小（位元組），呼叫前由呼叫端填入。</summary>
        public uint Length;
        /// <summary>記憶體使用百分比（0～100）。</summary>
        public uint MemoryLoad;
        /// <summary>作業系統可用的實體記憶體總量（位元組）。</summary>
        public ulong TotalPhys;
        /// <summary>目前可用的實體記憶體（位元組）。</summary>
        public ulong AvailPhys;
        /// <summary>認可上限（位元組）。</summary>
        public ulong TotalPageFile;
        /// <summary>剩餘可認可量（位元組）。</summary>
        public ulong AvailPageFile;
        /// <summary>呼叫端行程的虛擬位址空間總量。</summary>
        public ulong TotalVirtual;
        /// <summary>呼叫端行程尚未使用的虛擬位址空間。</summary>
        public ulong AvailVirtual;
        /// <summary>保留欄位，恆為 0。</summary>
        public ulong AvailExtendedVirtual;
    }

    /// <summary>單一計數器格式化後的值；只用 double 欄位。</summary>
    [StructLayout(LayoutKind.Explicit, Size = 16)]
    public struct PDH_FMT_COUNTERVALUE
    {
        /// <summary>PDH_CSTATUS_* 狀態碼。</summary>
        [FieldOffset(0)] public uint CStatus;
        /// <summary>格式化後的 double 值；CStatus 不是有效狀態時沒有意義。</summary>
        [FieldOffset(8)] public double DoubleValue;
    }

    /// <summary>開啟 PDH 查詢。</summary>
    [DllImport("pdh.dll", CharSet = CharSet.Unicode)]
    public static extern uint PdhOpenQueryW(string? dataSource, IntPtr userData, out IntPtr query);

    /// <summary>以英文計數器路徑加入計數器，不受作業系統語系影響。</summary>
    [DllImport("pdh.dll", CharSet = CharSet.Unicode)]
    public static extern uint PdhAddEnglishCounterW(IntPtr query, string fullCounterPath, IntPtr userData, out IntPtr counter);

    /// <summary>收集查詢內所有計數器的一筆原始資料。</summary>
    [DllImport("pdh.dll")]
    public static extern uint PdhCollectQueryData(IntPtr query);

    /// <summary>讀取萬用字元計數器展開後每個執行個體的格式化值。</summary>
    [DllImport("pdh.dll", CharSet = CharSet.Unicode)]
    public static extern uint PdhGetFormattedCounterArrayW(IntPtr counter, uint format, ref uint bufferSize, out uint itemCount, IntPtr itemBuffer);

    /// <summary>讀取單一計數器的格式化值。</summary>
    [DllImport("pdh.dll")]
    public static extern uint PdhGetFormattedCounterValue(IntPtr counter, uint format, out uint type, out PDH_FMT_COUNTERVALUE value);

    /// <summary>關閉 PDH 查詢並釋放其所有計數器。</summary>
    [DllImport("pdh.dll")]
    public static extern uint PdhCloseQuery(IntPtr query);

    /// <summary>取得處理器拓撲（核心、快取、封裝）的可變長度記錄串。</summary>
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetLogicalProcessorInformationEx(int relationship, IntPtr buffer, ref uint returnedLength);

    /// <summary>取得實體記憶體與認可量。</summary>
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GlobalMemoryStatusEx(ref MEMORYSTATUSEX buffer);

    /// <summary>取得主機板上實際安裝的記憶體總量（KB），含硬體保留的部分。</summary>
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetPhysicallyInstalledSystemMemory(out ulong totalMemoryInKilobytes);

    /// <summary>開機至今的毫秒數。</summary>
    [DllImport("kernel32.dll")]
    public static extern ulong GetTickCount64();

    /// <summary>查詢處理器功能旗標（例如虛擬化是否已啟用）。</summary>
    [DllImport("kernel32.dll")]
    public static extern bool IsProcessorFeaturePresent(uint processorFeature);
}
