# OSView 系統監看

一個「華麗版工作管理員效能頁」：CPU、記憶體、磁碟、網路、GPU、NPU／Neural Engine 的即時曲線與數字。
有 Windows 與 macOS 兩個 Rust 實作，外觀相同、各自讀自己平台的資料。

![macOS 版 CPU 頁](docs/screenshots/macos-cpu.png)

## 截圖

**macOS 版**（Mac mini M4）：記憶體頁沿用「活動監視器」的分類與記憶體壓力；GPU 頁是 Apple 晶片內建 GPU 的四條曲線；
「功耗與散熱」是 Mac 版才有的一頁，整機與 CPU、GPU 瓦數、分區溫度、風扇轉速都不需要 sudo。
CPU 頁在效能核心忙碌、時脈 15 秒平均卻低於上限 97% 時標出「降頻中」（回到 98% 以上才解除）；系統熱狀態離開「正常」時，CPU 頁右上角與側欄會亮出警示色。
MacBook 上會多一頁「電池」：電量、充電狀態、充放電功率、預估剩餘時間、健康度、循環次數、電池溫度、電源轉接器與轉換損耗、
各 USB-C 埠對外供電的瓦數（沒有電池的機型不顯示）。「記憶體頻寬」頁讀 PMP 的頻寬計數器（私有，每秒更新）：DRAM 讀寫總量，
以及 CPU 叢集、GPU、Neural Engine 等各單元送出的流量。「App 排行」依 CPU 能耗列出自己的 App（同一個 .app 的 Helper 合併），
附 CPU、GPU、記憶體與磁碟讀寫；root 與其他使用者的行程讀不到 CPU 細節，合計成一列（GPU 讀得到，列在「GPU 用最多」）；底部也列出正在阻止睡眠或螢幕關閉的 App。
記憶體頁加上置換活動曲線（壓縮、解壓縮、Swap 寫出與讀回的速率）。「連接埠」列出每個 USB-C 與 MagSafe 埠：
連線狀態、正在用的傳輸（USB 2／3、DisplayPort、Thunderbolt）、充電器協商規格、對外供電與插著的 USB 裝置，
下方是已連線藍牙裝置的電量（AirPods 的左右耳與充電盒，讀 system_profiler，約每 15 秒更新）與螢幕（解析度、更新率、亮度）。
磁碟頁加上內建 SSD 的 NVMe SMART（已用壽命、備用空間、累計讀寫、通電時數，不需 sudo）；Wi-Fi 頁加上訊號強度、雜訊、
頻道、標準與安全性（CoreWLAN；網路名稱需要定位權限，不顯示）。Neural Engine 頁也畫出媒體引擎：硬體影片編碼（AVE）、解碼（AVD）、縮放（MSR）有在讀寫記憶體的時間比例。

| 記憶體 | GPU | 功耗與散熱 |
|---|---|---|
| ![macOS 記憶體頁](docs/screenshots/macos-memory.png) | ![macOS GPU 頁](docs/screenshots/macos-gpu.png) | ![macOS 功耗與散熱頁](docs/screenshots/macos-power.png) |

後來加的四頁（用 `render/examples/mock_dump.rs` 的假資料畫的，App 名稱與數字是示意）：

| 電池 | 記憶體頻寬 |
|---|---|
| ![macOS 電池頁](docs/screenshots/macos-battery.png) | ![macOS 記憶體頻寬頁](docs/screenshots/macos-bandwidth.png) |

| App 排行 | 連接埠 |
|---|---|
| ![macOS App 排行頁](docs/screenshots/macos-apps.png) | ![macOS 連接埠頁](docs/screenshots/macos-ports.png) |

**Windows 版**（Intel 處理器、NVIDIA 顯示卡）：

| CPU | 記憶體 | 磁碟 |
|---|---|---|
| ![Windows CPU 頁](docs/screenshots/windows-cpu.png) | ![Windows 記憶體頁](docs/screenshots/windows-memory.png) | ![Windows 磁碟頁](docs/screenshots/windows-disk.png) |

| NPU | GPU |
|---|---|
| ![Windows NPU 頁](docs/screenshots/windows-npu.png) | ![Windows GPU 頁](docs/screenshots/windows-gpu.png) |

## 資料夾

| 資料夾 | 內容 |
|---|---|
| `windows/` | Windows 11 版（Win32 視窗＋Skia OpenGL）。crate：`core`（PDH、WMI、PawnIO 讀資料）、`render`（繪圖）、`app`（視窗） |
| `macos/` | macOS 版（winit＋Skia Metal，Apple 晶片）。crate：`model`（資料格式）、`core`（IOKit、IOReport、SMC 讀資料）、`render`（繪圖）、`app`（視窗）、`probe`（私有讀法的探測工具） |
| `docs/mockups/` | Mac 版的十種設計稿（`index.html` 是總覽），Mac 版採用 01「原版延續」 |

兩個實作的繪圖層目前是各自一份：Mac 版的 `render` 由 Windows 版複製後改寫（頁面依 Mac 讀得到的資料重排）。
曲線、卡片、光暈、數字平滑這些工具層兩邊仍然幾乎相同，之後可以抽成共用的 crate。

## 建置與執行

**Windows**（PowerShell）：

```powershell
cd windows
cargo build --release -p osview
# 正式版執行時會要求系統管理員權限（讀 CPU 溫度要用 PawnIO 驅動程式）；
# 建置前先設 $env:OSVIEW_AS_INVOKER = "1"，編出來的正式版就不要求提權（讀不到 CPU 溫度）
```

**macOS**（Apple 晶片，不需要 sudo）：

```sh
cd macos
./bundle.sh                 # 產生 macos/target/OSView.app，可直接雙擊
cargo run --release -p osview -- --dump 輸出資料夾   # 不開視窗，把每一頁畫成 PNG
cargo run --release -p osview-mac-probe -- summary  # 印出時脈、溫度、功耗等私有讀法的實測值
```

兩版都有標題列上的「畫面更新」（每秒重畫格數，預設 30）、「更新頻率」（取樣次數）與「曲線速度」設定。

## 授權

本專案以 [MIT 授權](LICENSE) 釋出。

例外：`windows/core/src/pawnio-modules/IntelMSR.bin` 是 PawnIO 專案的模組，採 LGPL-2.1 授權，
授權全文與來源說明在同一個資料夾的 `COPYING` 與 `README.md`。
