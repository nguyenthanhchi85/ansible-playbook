# PowerMenu (viết lại bằng Rust)

Bản viết lại bằng Rust các chức năng của **PowerMenu 1.51** (Thong Nguyen, 2002).
Chương trình thêm 4 mục vào **system menu** (menu khi bấm `Alt+Space` hoặc chuột
phải lên thanh tiêu đề) của mọi cửa sổ trên Windows:

| Mục | Tác dụng |
|---|---|
| **Priority** | Đổi độ ưu tiên (Realtime, High, Above Normal, Normal, Below Normal, Idle) của tiến trình sở hữu cửa sổ |
| **Transparency** | Độ trong suốt của cửa sổ: Opaque, 10% … 90% |
| **Always On Top** | Giữ cửa sổ luôn nằm trên các cửa sổ khác |
| **Minimize To Tray** | Ẩn cửa sổ khỏi taskbar và đặt một biểu tượng ở khay hệ thống; bấm chuột trái vào biểu tượng để khôi phục, chuột phải để có menu Restore / Close window |

Biểu tượng của PowerMenu ở khay hệ thống có menu: khôi phục từng cửa sổ hoặc tất
cả, bật/tắt từng chức năng, Help, About, Exit. Khi thoát, mọi cửa sổ đang ẩn
dưới khay được hiện lại và các mục đã thêm được gỡ khỏi system menu.

Yêu cầu: Windows 10 hoặc 11 (64-bit hoặc 32-bit).

## Cài đặt và chạy

Chép 4 file sau vào cùng một thư mục, ví dụ `C:\Program Files\PowerMenu`:

| File | Vai trò |
|---|---|
| `powermenu.exe` | Chương trình chính (64-bit) |
| `powermenu_hook.dll` | Hook nạp vào các ứng dụng 64-bit |
| `powermenu32.exe` | Trình phụ 32-bit, do `powermenu.exe` tự khởi động |
| `powermenu_hook32.dll` | Hook nạp vào các ứng dụng 32-bit |

Chạy `powermenu.exe`. Muốn tự chạy khi đăng nhập: tạo shortcut tới
`powermenu.exe` trong thư mục `shell:startup`.

Trên Windows 32-bit, chỉ cần `powermenu32.exe` và `powermenu_hook32.dll`
(chạy `powermenu32.exe`).

Gỡ cài đặt: thoát PowerMenu rồi xoá thư mục. Chương trình không ghi registry
hay file nào khác.

## Tham số dòng lệnh

Tương thích với PowerMenu 1.51. Nếu PowerMenu đang chạy, lệnh được chuyển cho
tiến trình đang chạy; nếu chưa chạy, PowerMenu khởi động rồi thực hiện lệnh.

| Tham số | Ý nghĩa |
|---|---|
| `-quiet` | Không hiện hộp thoại nào |
| `-close` | Thoát PowerMenu, hiện lại mọi cửa sổ đang ở khay |
| `-about` | Hiện hộp About |
| `-help` | Hiện trợ giúp |
| `-hideself on\|off` | Ẩn/hiện biểu tượng của chính PowerMenu ở khay |
| `-minimized on\|off "tiêu đề"` | Đưa xuống khay / khôi phục các cửa sổ có tiêu đề chứa chuỗi đó |
| `-topmost on\|off\|toggle "tiêu đề"` | Bật/tắt Always On Top cho các cửa sổ có tiêu đề chứa chuỗi đó |
| `-transparency "tiêu đề" mức` | Đặt độ trong suốt theo phần trăm (0 = đục, tối đa 95) |
| `-enable priority\|transparency\|alwaysontop\|minimizetotray` | Bật một chức năng trong system menu |
| `-disable priority\|transparency\|alwaysontop\|minimizetotray` | Tắt một chức năng |

Ví dụ:

```bat
powermenu.exe -hideself on
powermenu.exe -minimized on "Notepad"
powermenu.exe -topmost toggle "Notepad"
powermenu.exe -transparency "Notepad" 50
powermenu.exe -disable priority
powermenu.exe -quiet -close
```

So khớp tiêu đề không phân biệt hoa thường và tìm chuỗi con, như bản gốc.

## Cách hoạt động

```
powermenu.exe (64-bit)                         mọi ứng dụng 64-bit
 ├─ SetWindowsHookEx(WH_CALLWNDPROC,  ───────►  powermenu_hook.dll
 │                   WH_GETMESSAGE)              ├─ WM_INITMENUPOPUP: thêm mục vào system menu
 ├─ shared memory "Local\PowerMenuRs.Config"     ├─ WM_SYSCOMMAND: Priority / Transparency /
 │   (các chức năng đang bật)          ◄──────── │    Always On Top làm ngay trong tiến trình
 ├─ cửa sổ ẩn "PowerMenuRs.Main"       ◄──────── └─ Minimize To Tray: PostMessage về powermenu.exe
 │   (biểu tượng khay, WM_COPYDATA cho CLI)
 └─ powermenu32.exe -helper32  ──────────────►  powermenu_hook32.dll trong ứng dụng 32-bit
```

- Hook toàn cục của Windows chỉ nạp được DLL cùng kiến trúc, nên cần thêm bản
  32-bit cho các ứng dụng 32-bit. `powermenu32.exe -helper32` tự thoát khi
  `powermenu.exe` thoát.
- Mã lệnh của các mục menu là bội số của 16 và nhỏ hơn `0xF000`, theo quy ước
  của `WM_SYSCOMMAND`. Lệnh của PowerMenu bị đổi thành `WM_NULL` nên ứng dụng
  không nhận được.
- Mỗi lần system menu mở ra, các mục được dựng lại theo trạng thái hiện tại
  (dấu chọn ở Priority, Transparency, Always On Top).

Giới hạn (giống mọi chương trình dùng global hook):

- Ứng dụng chạy quyền Administrator chỉ có menu PowerMenu khi PowerMenu cũng
  chạy quyền Administrator (UIPI).
- Ứng dụng UWP/Store và một số ứng dụng tự vẽ menu (ví dụ cửa sổ dùng menu
  riêng thay cho system menu) không hiện các mục này.
- Realtime cần quyền phù hợp; không có quyền thì Windows tự hạ xuống High.

## Build

Mã nguồn là một Cargo workspace:

| Crate | Nội dung |
|---|---|
| `pm-common` | Tên, mã lệnh, shared memory, các thao tác cửa sổ dùng chung |
| `powermenu-hook` | `powermenu_hook.dll` (cdylib) |
| `powermenu` | `powermenu.exe`: khay hệ thống, dòng lệnh, trình phụ 32-bit |

Trên Windows (cần Rust và Visual Studio Build Tools):

```powershell
.\build.ps1
```

Cross-build từ Linux (cần mingw-w64):

```bash
rustup target add x86_64-pc-windows-gnu i686-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64 gcc-mingw-w64-i686
./build.sh
```

Kết quả nằm trong `dist/`. Kiểm thử phần đọc dòng lệnh: `cargo test -p powermenu`.

Muốn đổi chữ trên menu (ví dụ sang tiếng Việt), sửa module `labels` và
`PRIORITIES` trong `pm-common/src/lib.rs`, cùng menu khay trong
`powermenu/src/main.rs`.
