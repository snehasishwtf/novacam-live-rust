# NovaCam Live (Native Rust)

A lightweight, high-performance native Windows desktop RTSP/NVR camera grid monitor written in Rust. Built to replace old-school NVR/Hikvision desktop clients and the previous Electron + Node.js version with a fast, low-latency native binary.

---

## Transformation: Electron → Native Rust

The original Electron app (`cameraview`) ran an Express HTTP/WebSocket server in Node.js, spawned external `ffmpeg.exe` subprocesses to transcode RTSP feeds into MPEG-1 video, and decoded them in Chromium using JSMpeg.

This Rust rewrite removes Electron, Node.js, Express, WebSockets, JSMpeg, and all external `ffmpeg.exe` CLI subprocesses:

| Layer | Original Electron App | Native Rust Remake |
|-------|----------------------|--------------------|
| **Desktop Shell & UI** | Electron (`BrowserWindow`) + HTML/CSS/JS | Pure native GPU-accelerated GUI with `eframe` / `egui` (`0.29`) |
| **RTSP Ingestion** | External `ffmpeg.exe` child processes | Pure-Rust async RTSP client (`retina` `0.4.22` + `tokio`) |
| **Video Decoding** | `ffmpeg.exe` → MPEG-1 transcode → JSMpeg WebGL | In-process `libavcodec` + `libswscale` (`ffmpeg-next` `9.1.0`) with **D3D11VA** / **NVDEC** hardware acceleration and automatic software fallback |
| **Frame Transport** | Stdout pipe → Node.js → WebSocket → Browser | In-memory `Arc<Vec<u8>>` RGBA frames uploaded directly to `egui` GPU textures |
| **Credential Storage** | Electron `safeStorage` over fork IPC | Native Windows DPAPI (`CryptProtectData` / `CryptUnprotectData` via `windows-sys`) |
| **File Dialogs & Snapshots** | Browser download / HTML5 Canvas | Native Windows file dialogs (`rfd`) + direct PNG encoding (`image`) |

---

## Features

- **Hardware-Accelerated Live Grid**: `1×1`, `2×2`, and `3×3` configurable layouts with live FPS, transport (`TCP`/`UDP`), and decoder (`D3D11VA`/`NVDEC`/`SW`) indicators.
- **Instant Fullscreen & Arrow-Key Cycling**: Double-click any camera or click `⛶` for fullscreen; use `◀ Prev` / `▶ Next` or `Left` / `Right` arrow keys to cycle cameras (`Esc` to exit, `F11` for app fullscreen).
- **Zoom & Pan**: Mouse wheel zooms (`1×–5×`), drag pans, double-click resets.
- **Snapshots**: Click `📷` on any live feed to save a PNG snapshot.
- **Slot Management**: Assign, unassign, or swap camera slots (`⇄`), with collapsible sidebar and live clock.
- **NVR/IP Camera Templates**: Quick RTSP URL templates for Hikvision (Main/Sub) and Dahua streams, plus built-in mock test patterns.
- **Encrypted Config & Migration**: Stores RTSP URLs encrypted with Windows DPAPI in `%APPDATA%\novacam\NovaCamLive\config\config.json`, and supports importing/exporting `cameras.json`.

---

## Project Structure

```text
cameraview-rust/
├── .cargo/
│   └── config.toml        # FFMPEG_DIR and LIBCLANG_PATH environment configuration
├── Cargo.toml             # Dependencies & release optimization profile (LTO + strip)
├── README.md              # This file
└── src/
    ├── main.rs            # Native window entry point (eframe::run_native)
    ├── app.rs             # egui dashboard, sidebar, grid/fullscreen views, zoom/pan, modals
    ├── config.rs          # AppConfig, GridLayout, StreamQuality, DPAPI encryption, JSON import/export
    └── stream.rs          # StreamManager, retina RTSP client, D3D11VA/NVDEC decoder, mock generator
```

---

## Building from Source

### Prerequisites (Windows)
1. **Rust toolchain** (`rustup` / `x86_64-pc-windows-msvc`)
2. **Visual Studio C++ Build Tools** (`VCTools` workload for `link.exe`)
3. **FFmpeg Shared SDK** (`Gyan.FFmpeg.Shared` 9.1 — headers, `.lib`, and `.dll` files)
4. **LLVM** (`libclang` for `ffmpeg-sys-next` bindgen)

Paths for `FFMPEG_DIR` and `LIBCLANG_PATH` are pre-configured in `.cargo/config.toml`.

### Compile & Run
```powershell
cargo build --release
```
The compiled binary is written to `target\release\novacam_live.exe`. Ensure the FFmpeg shared `.dll` files (`avcodec-*.dll`, `avutil-*.dll`, `swscale-*.dll`, etc.) are placed alongside `novacam_live.exe` (or on `PATH`) when running standalone.

---

## Changelog & Stability Fixes

- **Initial Native Rewrite**:
  - Replaced Electron/Node.js/JSMpeg stack with `eframe`/`egui` + `retina` + `ffmpeg-next` (D3D11VA/NVDEC) + Windows DPAPI config encryption.
- **Stream Stall & Reconnect Fixes (`src/stream.rs`, `src/app.rs`)**:
  - **Dedicated Decode Threads**: Offloaded synchronous `libavcodec` + `swscale` decoding from the `tokio` async runtime to a dedicated OS thread per camera via a bounded `sync_channel(64)` (`try_send`), preventing decode work from starving RTSP/RTCP I/O across multiple cameras.
  - **Decoder Frame Draining**: Updated `decode_packet` to drain all available frames (`while receive_frame().is_ok()`) per packet to eliminate decoder lag.
  - **Transport Stability**: Avoided flipping `TCP → UDP` on transient drops when a session was already delivering frames; only switches transport after consecutive connection failures.
  - **Zero-Copy Frame Sharing**: Switched `VideoFrame.rgba` to `Arc<Vec<u8>>` to avoid cloning multi-megabyte RGBA buffers on the UI thread.
  - **Automatic Hardware → Software Fallback**: Automatically falls back from `D3D11VA`/`NVDEC` to software decoding if a hardware decoder stalls for >3 seconds / 50 packets without output.
  - **Seamless Fullscreen & Arrow-Key Switching**:
    - Updated `StreamManager` to resize `SwsContext` target dimensions (`target_w`/`target_h`) atomically in-place instead of tearing down and reconnecting RTSP when entering/exiting fullscreen.
    - Kept grid-assigned cameras connected while in fullscreen so `◀ Prev` / `▶ Next` and Left/Right arrow-key switching is instant with no NVR reconnect storm.
    - Replaced `handle.abort()` with `tokio::sync::Notify` for clean RTSP session teardown.
  - **Diagnostics**: Added rolling stream event logging to `%APPDATA%\novacam\NovaCamLive\config\stream.log`.
