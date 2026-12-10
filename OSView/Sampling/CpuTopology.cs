using System.Runtime.InteropServices;
using Microsoft.Win32;
using OSView.Native;

namespace OSView.Sampling;

/// <summary>
/// 【職責】開機後不會變的 CPU 靜態資訊：型號、插槽數、核心與邏輯處理器的對應、每顆核心是 P 還是 E、各層快取總量。
/// 【生命週期】程式啟動時用 Detect 建一次，之後唯讀共用。
/// 【設計備註】P/E 由作業系統回報的 EfficiencyClass 判斷（數字越大越偏效能），不假設編號 0～5 就是 P-core。
///   只處理處理器群組 0；本機 18 個邏輯處理器全在群組 0。
/// </summary>
internal sealed class CpuTopology
{
    /// <summary>處理器名稱，例如 Intel(R) Core(TM) Ultra 5 250K Plus；讀不到時是「CPU」。</summary>
    public required string Name { get; init; }

    /// <summary>插槽（封裝）數。</summary>
    public required int Sockets { get; init; }

    /// <summary>實體核心，依作業系統列舉順序；每顆記錄它涵蓋的邏輯處理器與是否為效能核心。</summary>
    public required IReadOnlyList<CoreInfo> Cores { get; init; }

    /// <summary>邏輯處理器總數。</summary>
    public required int LogicalProcessors { get; init; }

    /// <summary>L1、L2、L3 各層所有快取加總（位元組）；索引 0 是 L1。沒有的層是 0。</summary>
    public required long[] CacheBytesByLevel { get; init; }

    /// <summary>韌體是否已啟用虛擬化。</summary>
    public required bool VirtualizationEnabled { get; init; }

    /// <summary>效能核心數。所有核心 EfficiencyClass 都一樣（非混合架構）時，全部算效能核心。</summary>
    public int PerformanceCoreCount => Cores.Count(c => c.IsPerformance);

    /// <summary>節能核心數。</summary>
    public int EfficientCoreCount => Cores.Count - PerformanceCoreCount;

    /// <summary>
    /// 【行為】向作業系統查詢並組出拓撲；任何一項查不到時用保守的預設值，不丟例外。
    /// </summary>
    public static CpuTopology Detect()
    {
        var cores = ReadCores();
        long[] caches = ReadCaches();
        return new CpuTopology
        {
            Name = ReadName(),
            Sockets = Math.Max(1, CountRecords(NativeMethods.RelationProcessorPackage)),
            Cores = cores,
            LogicalProcessors = Environment.ProcessorCount,
            CacheBytesByLevel = caches,
            VirtualizationEnabled = NativeMethods.IsProcessorFeaturePresent(NativeMethods.PF_VIRT_FIRMWARE_ENABLED),
        };
    }

    private static string ReadName()
    {
        using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        return (key?.GetValue("ProcessorNameString") as string)?.Trim() ?? "CPU";
    }

    private static List<CoreInfo> ReadCores()
    {
        var raw = new List<(byte Eff, ulong Mask)>();
        ForEachRecord(NativeMethods.RelationProcessorCore, (p, _) =>
        {
            // PROCESSOR_RELATIONSHIP 自記錄起點 +8：Flags、+9：EfficiencyClass；GROUP_AFFINITY.Mask 在 +32
            byte eff = Marshal.ReadByte(p, 9);
            ulong mask = (ulong)Marshal.ReadInt64(p, 32);
            raw.Add((eff, mask));
        });
        byte maxEff = raw.Count == 0 ? (byte)0 : raw.Max(r => r.Eff);
        var cores = new List<CoreInfo>();
        foreach (var (eff, mask) in raw)
        {
            var lps = new List<int>();
            for (int i = 0; i < 64; i++)
                if ((mask & (1UL << i)) != 0) lps.Add(i);
            cores.Add(new CoreInfo(cores.Count, eff == maxEff, eff, lps));
        }
        return cores;
    }

    private static long[] ReadCaches()
    {
        var sums = new long[3];
        ForEachRecord(NativeMethods.RelationCache, (p, _) =>
        {
            // CACHE_RELATIONSHIP 自記錄起點 +8：Level（byte）、+12：CacheSize（uint）
            int level = Marshal.ReadByte(p, 8);
            long size = (uint)Marshal.ReadInt32(p, 12);
            if (level is >= 1 and <= 3) sums[level - 1] += size;
        });
        return sums;
    }

    private static int CountRecords(int relationship)
    {
        int n = 0;
        ForEachRecord(relationship, (_, _) => n++);
        return n;
    }

    private static void ForEachRecord(int relationship, Action<IntPtr, int> visit)
    {
        uint len = 0;
        NativeMethods.GetLogicalProcessorInformationEx(relationship, IntPtr.Zero, ref len);
        if (len == 0) return;
        IntPtr buf = Marshal.AllocHGlobal((int)len);
        try
        {
            if (!NativeMethods.GetLogicalProcessorInformationEx(relationship, buf, ref len)) return;
            int offset = 0;
            while (offset < len)
            {
                IntPtr rec = buf + offset;
                int size = Marshal.ReadInt32(rec, 4);
                if (size <= 0) break;
                visit(rec, size);
                offset += size;
            }
        }
        finally
        {
            Marshal.FreeHGlobal(buf);
        }
    }
}

/// <summary>
/// 一顆實體核心：Index 是作業系統列舉順序，IsPerformance 表示屬於最高 EfficiencyClass（P-core），
/// LogicalProcessors 是它涵蓋的邏輯處理器編號（本機沒有超執行緒，每顆一個）。
/// </summary>
internal sealed record CoreInfo(int Index, bool IsPerformance, byte EfficiencyClass, IReadOnlyList<int> LogicalProcessors);
