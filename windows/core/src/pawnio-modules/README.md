# PawnIO 模組

`IntelMSR.bin` 是 PawnIO 驅動程式的官方模組（已簽章的編譯結果），OSView 用它讀 Intel CPU 的溫度 MSR。
本專案沒有修改它，只是原樣嵌入執行檔（`core/src/pawnio.rs` 的 `include_bytes!`）。

- 作者：namazso
- 原始碼：https://github.com/namazso/PawnIO.Modules （`IntelMSR.p`）
- 授權：GNU Lesser General Public License 2.1，全文見同資料夾的 `COPYING`（取自上述專案）
- 取得方式：從 LibreHardwareMonitorLib 0.9.6 的內嵌資源 `LibreHardwareMonitor.Resources.PawnIo.IntelMSR.bin` 原樣抽出
- SHA-256：`ED41A0D0DE082F4668A9CACCB9681EBBAD97A8ED3452C41918DDA1EB454B77A9`

要換成較新的官方版本，可以從 PawnIO.Modules 的 Releases 下載已簽章的 `IntelMSR.bin` 覆蓋這個檔。
PawnIO 驅動程式本身（GPL-2.0）不隨本專案散布，使用者要自行安裝（https://pawnio.eu/）。