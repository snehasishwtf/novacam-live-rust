# NovaCam Live — Project & Session Context

- **Conversation ID**: `a7902dd6-b9ac-4a48-9a2c-46863bb10f7c`
- **Original Electron App**: `C:\Users\Administrator\Desktop\cameraview` (untouched)
- **Rust Project**: `C:\Users\Administrator\Desktop\cameraview-rust`
- **Installer Output**: `C:\Users\Administrator\Desktop\cameraview-rust\dist\NovaCamLive-Setup-2.0.0.exe`

## Architecture Summary
- **UI**: Pure native `eframe` / `egui` (`0.29`) in [src/app.rs](src/app.rs) and [src/main.rs](src/main.rs).
- **RTSP & Decode**: Pure-Rust `retina` (`0.4.22`) + `tokio` (`1.42`) feeding a per-camera decode thread running `ffmpeg-next` (`9.1.0`) (`libavcodec` + `libswscale`) with `D3D11VA` → `CUDA` → `SW` fallback in [src/stream.rs](src/stream.rs).
- **Config & Security**: Windows DPAPI (`CryptProtectData` / `CryptUnprotectData` via `windows-sys`) for RTSP URLs at rest, stored at `%APPDATA%\novacam\NovaCamLive\config\config.json` ([src/config.rs](src/config.rs)).
- **Logs**: Rolling stream diagnostics at `%APPDATA%\novacam\NovaCamLive\config\stream.log`.

## Build & Packaging
- `.cargo/config.toml` pins `FFMPEG_DIR` (`Gyan.FFmpeg.Shared` 9.1) and `LIBCLANG_PATH` (`C:\Program Files\LLVM\bin`).
- Build release binary: `cargo build --release` → `target\release\novacam_live.exe` (keep FFmpeg `.dll` files alongside it).
- Build Windows installer: `ISCC.exe installer.iss` → `dist\NovaCamLive-Setup-2.0.0.exe`.

## Observed Performance (9 live streams on RTX 3070 Ti)
- ~404 MB Working Set RAM, ~4.0% CPU (16 logical cores), ~11% GPU video decode (`D3D11VA` / NVDEC), ~7% GPU shaders.

## Potential Future Enhancements
- Zero-copy GPU NV12 → RGBA conversion (via `wgpu` + D3D11/CUDA interop) to eliminate `av_hwframe_transfer_data` and CPU `swscale`.
- Audio playback support (`cpal` / `rodio` from `retina` audio frames).
- ONVIF camera auto-discovery on LAN.
