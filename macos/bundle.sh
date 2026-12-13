#!/bin/zsh
# 把 release 版的 osview 包成 OSView.app（放在 macos/target/OSView.app），可以直接雙擊或拖進「應用程式」。
# 用法：./bundle.sh
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release -p osview
app=target/OSView.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/osview "$app/Contents/MacOS/OSView"
# 圖示由 render/examples/make_icon.rs 畫出 app/assets/icon_1024.png，再用 iconutil 轉成 OSView.icns
cp app/assets/OSView.icns "$app/Contents/Resources/OSView.icns"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>OSView</string>
  <key>CFBundleDisplayName</key><string>OSView 系統監看</string>
  <key>CFBundleIdentifier</key><string>local.osview.mac</string>
  <key>CFBundleExecutable</key><string>OSView</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>OSView</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleDevelopmentRegion</key><string>zh_TW</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$app" >/dev/null 2>&1 || true
echo "已建立 $app"
