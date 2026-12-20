# Build trên Windows (Rust + Visual Studio Build Tools). Kết quả nằm trong dist\.
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
cargo build --release --target i686-pc-windows-msvc
Remove-Item -Recurse -Force dist -ErrorAction SilentlyContinue
New-Item -ItemType Directory dist | Out-Null
Copy-Item target\x86_64-pc-windows-msvc\release\powermenu.exe      dist\powermenu.exe
Copy-Item target\x86_64-pc-windows-msvc\release\powermenu_hook.dll dist\powermenu_hook.dll
Copy-Item target\i686-pc-windows-msvc\release\powermenu.exe        dist\powermenu32.exe
Copy-Item target\i686-pc-windows-msvc\release\powermenu_hook.dll   dist\powermenu_hook32.dll
Copy-Item README.md dist\
Get-ChildItem dist
