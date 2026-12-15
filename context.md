# Ngữ cảnh dự án: peaZL (Portable Minimalist Zalo Client)

- **Nguồn gốc:** Đã lược bỏ `.git`, `docs/`, `scripts/`, `packaging/` và thư mục `assets/` (3.6 MB) để tối ưu dung lượng upload.
- **Môi trường đích:** Windows x64 (`windows-latest` trên GitHub Actions), chạy portable không cần cài đặt, file thực thi duy nhất `peaZL.exe` + thư mục `data/` tự sinh cạnh file `.exe`.
- **Cấu trúc workspace hiện tại:**
  - `src/` — Tầng UI GPUI, AppStore, tích hợp hệ thống (`main.rs`, `app/`, `ui/`, `system/`).
  - `crates/zalo-core/` — Giao thức lõi: đăng nhập QR, mã hóa HTTP envelope, WebSocket, `sync-v2`.
  - `crates/zalo-app/` — AppCore, SQLCipher + FTS5, đồng bộ lịch sử, media, call.
  - `crates/zalo-media/` — Codec âm thanh/video & thiết bị
  - `build.rs` — Nhúng icon/tài nguyên Windows từ `assets/` (trên máy local vẫn giữ nguyên thư mục `assets/`).
- **Lộ trình ưu tiên khi chỉnh sửa:**
  1. Gỡ `zalo-media` và cắt toàn bộ luồng call/media/updater khỏi `Cargo.toml`, `zalo-app` và `src/`.
  2. Chuyển cơ chế lưu trữ DB/cache/config sang đường dẫn tương đối `./data/` cạnh `peaZL.exe`.
  3. Giao diện hiện đại trực quan `src/ui/`
  4. Cấu hình `[[bin]] name = "peaZL"` và `.github/workflows/build.yml` build Windows release artifact.