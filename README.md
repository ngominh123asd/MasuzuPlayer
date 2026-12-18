<div align="center">
  <img src="./assets/icons/masuzu-player.png" alt="Masuzu Player Icon" width="96" height="96" />
  <h1>Masuzu Player</h1>
  <p><strong>Trình phát video &amp; âm thanh siêu nhẹ cho Windows 11 mang phong cách macOS QuickTime, viết bằng Rust.</strong></p>

  <p>
    <a href="https://github.com/ngominh123asd/MasuzuPlayer/releases/latest">
      <img src="https://img.shields.io/github/v/release/ngominh123asd/MasuzuPlayer?label=Download&color=2ea44f" alt="Download Release" />
    </a>
    <img src="https://img.shields.io/badge/Rust-1.85%2B-orange?logo=rust" alt="Rust 1.85+" />
    <img src="https://img.shields.io/badge/Platform-Windows%2011%20x64-0078D4?logo=windows11" alt="Windows 11 x64" />
    <img src="https://img.shields.io/badge/License-MIT-green" alt="MIT License" />
  </p>

  <img src="./docs/screenshots/video-playback.jpg" alt="Masuzu Player Video Playback" width="840" />
</div>

---

## Tải về & Cài đặt

Tải bộ cài đặt chính thức mới nhất cho **Windows 10 / 11 (64-bit)** tại trang [**GitHub Releases**](https://github.com/ngominh123asd/MasuzuPlayer/releases/latest):

- **`MasuzuPlayer-Setup-1.0.0.exe`** — đã đóng gói sẵn ứng dụng, `libmpv-2.dll` (LGPL) và tùy chọn liên kết định dạng media mặc định, chỉ cần tải về và chạy để cài đặt (không cần cài thêm thư viện ngoài).

---

## Tính năng nổi bật

- **Giao diện macOS QuickTime tinh gọn**: Cửa sổ không viền với đèn giao thông đỏ/vàng/xanh, thanh tiêu đề căn giữa tự động chạy chữ (marquee) subpixel 60 FPS mượt mà khi tên tệp dài, thanh điều khiển HUD nổi tự ẩn khi xem video và menu popover chuyển cảnh mượt.
- **Kiến trúc 2 engine tối ưu RAM & CPU cực thấp**:
  - **Video (lên tới 4K 60fps AV1 / HEVC / H.264)**: Sử dụng `libmpv` zero-copy (`vo=gpu`, `gpu-api=d3d11`, `hwdec=d3d11va`) kết hợp lớp phủ DirectComposition HUD tách riêng -> RAM riêng tư (`WSPriv`) chỉ **`~12–18 MB`**, CPU **`~0.25%`** (Task Manager) khi phát 4K ổn định.
  - **Âm thanh (MP3 / AAC / M4A / FLAC / WAV / OGG)**: Bộ giải mã thuần Rust (`symphonia`) + Win32 `waveOut` cùng trình vẽ GDI/SDF gọn nhẹ, **không nạp** `libmpv` hay Direct3D/Direct2D -> RAM riêng tư chỉ **`~0.65–1.5 MB`**, CPU **`< 0.2%`**.
- **Điều khiển phát đầy đủ**: Tua chính xác từng giây không nhảy lùi, giữ nút tua nhanh/lùi nhiều cấp (`2×–16×`), lặp lại (`L`), phát lại từ đầu, chỉnh tốc độ (`0.5×–2.0×`), chọn rãnh âm thanh & phụ đề rời, Picture-in-Picture (`P`), toàn màn hình (`F`), tự động lưu và tiếp tục vị trí xem dở, hỗ trợ giao diện **Tiếng Việt / Tiếng Anh**.
- **Định dạng hỗ trợ**:
  - **Video**: `.mp4`, `.mov`, `.mkv`, `.webm`, `.avi`, `.ts`, `.m4v`
  - **Âm thanh**: `.mp3`, `.aac`, `.m4a`, `.flac`, `.wav`, `.ogg`, `.opus`
  - **Phụ đề**: `.srt`, `.ass`, `.ssa`, `.vtt`, `.sub`

---

## Hình ảnh giao diện

### Phát video 4K với thanh điều khiển HUD nổi
![Phát video 4K với HUD nổi](./docs/screenshots/video-playback.jpg)

### Chế độ phát nhạc thu gọn & chạy chữ tiêu đề 60 FPS
![Chế độ phát nhạc thu gọn](./docs/screenshots/audio-mode.png)

### Cửa sổ chờ kéo-thả tệp
![Cửa sổ chờ kéo thả tệp](./docs/screenshots/idle-window.png)

---

## Phím tắt

| Phím tắt | Chức năng |
| --- | --- |
| `Space` / `K` | Phát / Tạm dừng |
| `Ctrl+O` | Mở tệp media |
| `←` / `→` | Tua lùi / tới 5 giây |
| `Ctrl+←` / `Ctrl+→` | Tua lùi / tới 10 giây |
| `↑` / `↓` hoặc cuộn chuột | Tăng / giảm âm lượng |
| `M` | Tắt / bật tiếng |
| `L` | Bật / tắt lặp lại (Loop) |
| `F` / `Alt+Enter` / nhấp đúp | Bật / tắt toàn màn hình |
| `P` | Bật / tắt Picture-in-Picture (PiP) |
| `H` | Ghim / bỏ ghim thanh điều khiển HUD |
| `Esc` | Đóng menu / thoát toàn màn hình hoặc PiP |
| `Ctrl+W` | Đóng ứng dụng |

---

## Cấu trúc dự án

- [`crates/core`](./crates/core) — Động cơ phát thuần Rust cho âm thanh (`symphonia` + `waveOut`), cầu nối `libmpv` an toàn cho video/định dạng mở rộng, cấu hình người dùng và lưu vị trí xem dở (`resume`).
- [`crates/render`](./crates/render) — Trình vẽ Direct3D 11 / Direct2D / DirectComposition cho lớp phủ video và trình vẽ GDI/SDF + marquee subpixel siêu nhẹ cho chế độ âm thanh / cửa sổ chờ.
- [`crates/ui`](./crates/ui) — Tính toán bố cục HUD macOS QuickTime, bảng phím tắt, menu popover, chuyển động (`UiMotion`) và đa ngôn ngữ.
- [`crates/platform_windows`](./crates/platform_windows) — Tích hợp Win32 (cửa sổ không viền, cửa sổ con `VideoSurfaceHost`, Z-order overlay, luôn ở trên cùng, Picture-in-Picture, bộ đếm thời gian độ phân giải cao, quản lý working set).
- [`crates/app`](./crates/app) — Ứng dụng chính (`masuzu-player.exe`) điều phối sự kiện `winit`, bộ giải mã, HUD và cửa sổ.
- [`assets/`](./assets) — Token giao diện (`tokens.toml`), phông chữ Inter và biểu tượng ứng dụng.
- [`installer/`](./installer) — Kịch bản Inno Setup 6 (`MasuzuPlayer.iss`, `build-installer.ps1`) tạo bộ cài Windows x64 kèm liên kết định dạng tệp.

---

## Biên dịch & Đóng gói

### Yêu cầu môi trường
- **Rust 1.85+** với toolchain MSVC Windows x64 (`x86_64-pc-windows-msvc`).
- **Windows SDK** (cung cấp `fxc.exe` để biên dịch HLSL shaders).
- **`libmpv-2.dll`** (bản LGPL x64) đặt tại `.runtime/libmpv-2.dll` (và đặt cạnh tệp `.exe` khi chạy bản đóng gói).
- **Inno Setup 6** (tùy chọn, nếu muốn tạo tệp cài đặt `.exe`).

### Lệnh thực thi

```powershell
# Chạy toàn bộ unit tests
cargo test --workspace

# Chạy bản release
cargo run --release --bin masuzu-player

# Đóng gói bộ cài đặt Windows (tạo ra dist\MasuzuPlayer-Setup-1.0.0.exe)
powershell -ExecutionPolicy Bypass -File .\installer\build-installer.ps1
```

---

## Giấy phép & Ghi chú

- Mã nguồn **Masuzu Player** được phát hành theo giấy phép **MIT License** ([`LICENSE`](./LICENSE)).
- Thư viện `libmpv-2.dll` (nếu phân phối kèm bản phát hành) tuân thủ giấy phép **LGPL**.
- Phông chữ **Inter** sử dụng theo giấy phép **SIL Open Font License** ([`assets/fonts/LICENSE.txt`](./assets/fonts/LICENSE.txt)).
