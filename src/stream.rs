use crate::config::{config_dir, CameraConfig, StreamQuality};
use chrono::Local;
use eframe::egui;
use ffmpeg_next::ffi;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::software::scaling::{context::Context as SwsContext, flag::Flags as SwsFlags};
use ffmpeg_next::util::frame::video::Video as FfmpegVideoFrame;
use futures::StreamExt;
use retina::client::{Credentials, PlayOptions, Session, SessionOptions, SetupOptions, Transport};
use retina::codec::{CodecItem, ParametersRef};
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use url::Url;

static FFMPEG_INIT: Once = Once::new();
static LOG_MUTEX: Mutex<()> = Mutex::new(());

fn log_stream(cam_name: &str, msg: &str) {
    let Ok(_guard) = LOG_MUTEX.lock() else {
        return;
    };
    let path = config_dir().join("stream.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 1_000_000 {
            let _ = std::fs::write(&path, "");
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let _ = writeln!(f, "[{ts}] [{cam_name}] {msg}");
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamStatus {
    Connecting,
    Live,
    Reconnecting,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub frame_id: u64,
}

#[derive(Debug, Clone)]
pub struct StreamSnapshotInfo {
    pub status: StreamStatus,
    pub transport: String,
    pub fps: f32,
}

struct SharedStreamState {
    frame: Mutex<Option<VideoFrame>>,
    status: Mutex<StreamStatus>,
    transport: Mutex<String>,
    fps: Mutex<f32>,
    target_w: AtomicU32,
    target_h: AtomicU32,
}

struct ActiveStream {
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    handle: Option<JoinHandle<()>>,
    shared: Arc<SharedStreamState>,
    rtsp_url: String,
    is_mock: bool,
}

impl ActiveStream {
    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.stop_notify.notify_waiters();
        // Let the Tokio task exit cleanly on its own (dropping retina::Session for TEARDOWN)
        // instead of aborting mid-socket.
        self.handle.take();
    }
}

pub struct StreamManager {
    runtime: Runtime,
    streams: HashMap<String, ActiveStream>,
}

impl StreamManager {
    pub fn new(_configured_ffmpeg: &str) -> Self {
        FFMPEG_INIT.call_once(|| {
            let _ = ffmpeg_next::init();
            unsafe {
                ffi::av_log_set_level(ffi::AV_LOG_ERROR);
            }
        });

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .expect("Failed to create Tokio runtime for RTSP streams");

        Self {
            runtime,
            streams: HashMap::new(),
        }
    }

    pub fn ffmpeg_display_path(&self) -> String {
        "In-process libavcodec (D3D11VA / NVDEC) + retina RTSP".to_string()
    }

    /// Synchronize active native RTSP workers with the set of cameras currently visible in the UI.
    pub fn sync_visible_cameras(
        &mut self,
        visible_cameras: &[&CameraConfig],
        quality: StreamQuality,
        fullscreen_cam_id: Option<&str>,
        ctx: &egui::Context,
    ) {
        let wanted_ids: HashSet<&str> = visible_cameras.iter().map(|c| c.id.as_str()).collect();

        let to_remove: Vec<String> = self
            .streams
            .iter()
            .filter_map(|(id, stream)| {
                let cam = visible_cameras.iter().find(|c| c.id == *id);
                match cam {
                    None => Some(id.clone()),
                    Some(c) if c.rtsp_url != stream.rtsp_url || c.is_mock != stream.is_mock => {
                        Some(id.clone())
                    }
                    _ => None,
                }
            })
            .collect();

        for id in to_remove {
            if let Some(mut stream) = self.streams.remove(&id) {
                stream.stop();
            }
        }

        for cam in visible_cameras {
            if !wanted_ids.contains(cam.id.as_str()) {
                continue;
            }
            let cam_quality = if fullscreen_cam_id == Some(cam.id.as_str()) {
                StreamQuality::Hd
            } else {
                quality
            };
            let (tw, th) = cam_quality.dimensions();

            if let Some(existing) = self.streams.get(&cam.id) {
                // Update target decode/scale resolution in-place without tearing down RTSP!
                existing.shared.target_w.store(tw, Ordering::Relaxed);
                existing.shared.target_h.store(th, Ordering::Relaxed);
            } else {
                if !cam.is_mock && cam.rtsp_url.trim().is_empty() {
                    continue;
                }
                let active = self.spawn_stream_worker((*cam).clone(), cam_quality, ctx.clone());
                self.streams.insert(cam.id.clone(), active);
            }
        }
    }

    pub fn restart_camera(&mut self, cam: &CameraConfig, quality: StreamQuality, ctx: &egui::Context) {
        if let Some(mut old) = self.streams.remove(&cam.id) {
            old.stop();
        }
        if cam.is_mock || !cam.rtsp_url.trim().is_empty() {
            let active = self.spawn_stream_worker(cam.clone(), quality, ctx.clone());
            self.streams.insert(cam.id.clone(), active);
        }
    }

    pub fn stop_all(&mut self) {
        for (_, mut stream) in self.streams.drain() {
            stream.stop();
        }
    }

    pub fn active_count(&self) -> usize {
        self.streams.len()
    }

    pub fn get_info(&self, cam_id: &str) -> Option<StreamSnapshotInfo> {
        let s = self.streams.get(cam_id)?;
        let status = s
            .shared
            .status
            .lock()
            .map(|g| g.clone())
            .unwrap_or(StreamStatus::Connecting);
        let transport = s
            .shared
            .transport
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let fps = s.shared.fps.lock().map(|g| *g).unwrap_or(0.0);
        Some(StreamSnapshotInfo {
            status,
            transport,
            fps,
        })
    }

    pub fn take_new_frame(&self, cam_id: &str, last_seen_frame_id: u64) -> Option<VideoFrame> {
        let s = self.streams.get(cam_id)?;
        let guard = s.shared.frame.lock().ok()?;
        let frame = guard.as_ref()?;
        if frame.frame_id > last_seen_frame_id {
            Some(frame.clone())
        } else {
            None
        }
    }

    pub fn latest_frame(&self, cam_id: &str) -> Option<VideoFrame> {
        let s = self.streams.get(cam_id)?;
        let guard = s.shared.frame.lock().ok()?;
        guard.clone()
    }

    fn spawn_stream_worker(
        &self,
        cam: CameraConfig,
        quality: StreamQuality,
        ctx: egui::Context,
    ) -> ActiveStream {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_notify = Arc::new(Notify::new());
        let (tw, th) = quality.dimensions();
        let shared = Arc::new(SharedStreamState {
            frame: Mutex::new(None),
            status: Mutex::new(StreamStatus::Connecting),
            transport: Mutex::new(if cam.is_mock {
                "MOCK".to_string()
            } else {
                "TCP".to_string()
            }),
            fps: Mutex::new(0.0),
            target_w: AtomicU32::new(tw),
            target_h: AtomicU32::new(th),
        });

        let stop_clone = stop_flag.clone();
        let notify_clone = stop_notify.clone();
        let shared_clone = shared.clone();
        let rtsp_url = cam.rtsp_url.clone();
        let is_mock = cam.is_mock;

        let handle = if is_mock {
            self.runtime.spawn(async move {
                run_mock_stream(stop_clone, shared_clone, ctx).await;
            })
        } else {
            let url_clone = rtsp_url.clone();
            let name_clone = cam.name.clone();
            self.runtime.spawn(async move {
                run_rtsp_stream(name_clone, url_clone, stop_clone, notify_clone, shared_clone, ctx)
                    .await;
            })
        };

        ActiveStream {
            stop_flag,
            stop_notify,
            handle: Some(handle),
            shared,
            rtsp_url,
            is_mock,
        }
    }
}

impl Drop for StreamManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

async fn run_mock_stream(
    stop_flag: Arc<AtomicBool>,
    shared: Arc<SharedStreamState>,
    ctx: egui::Context,
) {
    let width = 640u32;
    let height = 360u32;
    let mut frame_id = 0u64;
    let mut ticker = tokio::time::interval(Duration::from_millis(40));

    if let Ok(mut st) = shared.status.lock() {
        *st = StreamStatus::Live;
    }
    if let Ok(mut f) = shared.fps.lock() {
        *f = 25.0;
    }

    let bars: [[u8; 4]; 7] = [
        [220, 220, 220, 255], // White
        [220, 220, 40, 255],  // Yellow
        [40, 220, 220, 255],  // Cyan
        [40, 220, 40, 255],   // Green
        [220, 40, 220, 255],  // Magenta
        [220, 40, 40, 255],   // Red
        [40, 40, 220, 255],   // Blue
    ];

    let mut rgba = vec![0u8; (width * height * 4) as usize];
    while !stop_flag.load(Ordering::SeqCst) {
        ticker.tick().await;
        frame_id += 1;
        let bar_x_offset = ((frame_id * 4) % width as u64) as u32;

        for y in 0..height {
            for x in 0..width {
                let idx = ((y * width + x) * 4) as usize;
                if y > height - 60 && x >= bar_x_offset && x < bar_x_offset + 40 {
                    rgba[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
                } else {
                    let bar_idx = ((x * 7) / width) as usize;
                    rgba[idx..idx + 4].copy_from_slice(&bars[bar_idx.min(6)]);
                }
            }
        }

        if let Ok(mut guard) = shared.frame.lock() {
            *guard = Some(VideoFrame {
                width,
                height,
                rgba: Arc::new(rgba.clone()),
                frame_id,
            });
        }
        ctx.request_repaint();
    }
}

async fn run_rtsp_stream(
    cam_name: String,
    raw_url: String,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    shared: Arc<SharedStreamState>,
    ctx: egui::Context,
) {
    let mut use_tcp = true;
    let mut consecutive_failures: u32 = 0;

    while !stop_flag.load(Ordering::SeqCst) {
        let transport_label = if use_tcp { "TCP" } else { "UDP" };
        if let Ok(mut t) = shared.transport.lock() {
            *t = transport_label.to_string();
        }
        if let Ok(mut st) = shared.status.lock() {
            *st = if consecutive_failures == 0 {
                StreamStatus::Connecting
            } else {
                StreamStatus::Reconnecting
            };
        }
        ctx.request_repaint();

        match stream_once(
            &cam_name,
            &raw_url,
            use_tcp,
            &stop_flag,
            &stop_notify,
            &shared,
            &ctx,
        )
        .await
        {
            Ok(()) => {
                consecutive_failures = 0;
            }
            Err((err, had_frames)) => {
                consecutive_failures += 1;
                log_stream(
                    &cam_name,
                    &format!("Session ended (had_frames={had_frames}, failures={consecutive_failures}): {err}"),
                );
                // Only switch transport if the current one failed to deliver frames twice in a row.
                // If it was already streaming frames and hit a transient drop, stay on the working transport.
                if !had_frames && consecutive_failures >= 2 {
                    use_tcp = !use_tcp;
                }
                if let Ok(mut st) = shared.status.lock() {
                    *st = if consecutive_failures >= 4 {
                        StreamStatus::Error(err)
                    } else {
                        StreamStatus::Reconnecting
                    };
                }
                if let Ok(mut f) = shared.fps.lock() {
                    *f = 0.0;
                }
                ctx.request_repaint();
            }
        }

        if stop_flag.load(Ordering::SeqCst) {
            break;
        }
        let backoff_ms = if consecutive_failures <= 1 { 400 } else { 1500 };
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
            _ = stop_notify.notified() => break,
        }
    }
}

async fn stream_once(
    cam_name: &str,
    raw_url: &str,
    use_tcp: bool,
    stop_flag: &Arc<AtomicBool>,
    stop_notify: &Arc<Notify>,
    shared: &Arc<SharedStreamState>,
    ctx: &egui::Context,
) -> Result<(), (String, bool)> {
    let mut parsed = Url::parse(raw_url).map_err(|e| (format!("Invalid RTSP URL: {e}"), false))?;
    let creds = if !parsed.username().is_empty() || parsed.password().is_some() {
        let c = Credentials {
            username: parsed.username().to_string(),
            password: parsed.password().unwrap_or_default().to_string(),
        };
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        Some(c)
    } else {
        None
    };

    let session_opts = SessionOptions::default().creds(creds);
    let mut session = Session::describe(parsed, session_opts)
        .await
        .map_err(|e| (format!("RTSP DESCRIBE failed: {e}"), false))?;

    let (video_idx, codec_id, extradata) = {
        let mut found = None;
        for (idx, stream) in session.streams().iter().enumerate() {
            if stream.media() == "video" {
                let enc = stream.encoding_name().to_lowercase();
                let cid = match enc.as_str() {
                    "h264" => Some(ffmpeg_next::codec::Id::H264),
                    "h265" | "hevc" => Some(ffmpeg_next::codec::Id::HEVC),
                    _ => None,
                };
                if let Some(cid) = cid {
                    let extra = match stream.parameters() {
                        Some(ParametersRef::Video(vp)) => vp.extra_data().to_vec(),
                        _ => Vec::new(),
                    };
                    found = Some((idx, cid, extra));
                    break;
                }
            }
        }
        found.ok_or_else(|| ("No supported H.264/H.265 video stream found".to_string(), false))?
    };

    let transport = if use_tcp {
        Transport::Tcp(Default::default())
    } else {
        Transport::Udp(Default::default())
    };

    session
        .setup(video_idx, SetupOptions::default().transport(transport))
        .await
        .map_err(|e| (format!("RTSP SETUP failed: {e}"), false))?;

    let mut demuxed = session
        .play(PlayOptions::default())
        .await
        .map_err(|e| (format!("RTSP PLAY failed: {e}"), false))?
        .demuxed()
        .map_err(|e| (format!("RTSP demuxer error: {e}"), false))?;

    let init_w = shared.target_w.load(Ordering::Relaxed);
    let init_h = shared.target_h.load(Ordering::Relaxed);
    let decoder = NativeVideoDecoder::new(codec_id, &extradata, init_w, init_h)
        .map_err(|e| (e, false))?;

    log_stream(
        cam_name,
        &format!(
            "PLAY started ({}, decoder={}, target={}x{})",
            if use_tcp { "TCP" } else { "UDP" },
            decoder.hw_label(),
            init_w,
            init_h
        ),
    );

    // Offload synchronous FFmpeg decoding + swscale to a dedicated OS thread so it never
    // starves the Tokio async I/O reactor (which would stall other cameras' RTSP/RTCP).
    let (pkt_tx, pkt_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(256);
    let dec_stop = stop_flag.clone();
    let dec_shared = shared.clone();
    let dec_ctx = ctx.clone();
    let dec_cam_name = cam_name.to_string();
    let dec_transport = if use_tcp { "TCP" } else { "UDP" };
    let dec_extradata = extradata.clone();

    let decode_thread = std::thread::spawn(move || {
        let mut decoder = decoder;
        let mut frame_id = 0u64;
        let mut fps_window_start = Instant::now();
        let mut fps_counter = 0u32;
        let mut got_first_frame = false;
        let mut packets_since_last_frame = 0u32;
        let mut last_frame_time = Instant::now();
        let mut logged_stall = false;

        while !dec_stop.load(Ordering::SeqCst) {
            let mut current_pkt = match pkt_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(p) => p,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if got_first_frame
                        && !logged_stall
                        && last_frame_time.elapsed() >= Duration::from_secs(2)
                    {
                        logged_stall = true;
                        log_stream(
                            &dec_cam_name,
                            "Stream paused >2s (waiting for RTSP packets)",
                        );
                    }
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };

            let tw = dec_shared.target_w.load(Ordering::Relaxed);
            let th = dec_shared.target_h.load(Ordering::Relaxed);

            // Drain any queued burst packets: decode reference frames without wasting
            // GPU->CPU transfer or swscale on stale frames, then convert only the newest.
            loop {
                match pkt_rx.try_recv() {
                    Ok(newer_pkt) => {
                        let _ = decoder.decode_packet(&current_pkt, tw, th, false);
                        current_pkt = newer_pkt;
                    }
                    Err(_) => break,
                }
            }

            match decoder.decode_packet(&current_pkt, tw, th, true) {
                Ok(Some(rgba)) => {
                    if logged_stall {
                        log_stream(
                            &dec_cam_name,
                            &format!(
                                "Stream resumed after {:.2}s",
                                last_frame_time.elapsed().as_secs_f32()
                            ),
                        );
                        logged_stall = false;
                    }
                    packets_since_last_frame = 0;
                    last_frame_time = Instant::now();
                    if !got_first_frame {
                        got_first_frame = true;
                        if let Ok(mut st) = dec_shared.status.lock() {
                            *st = StreamStatus::Live;
                        }
                        if let Ok(mut t) = dec_shared.transport.lock() {
                            *t = format!("{dec_transport} • {}", decoder.hw_label());
                        }
                    }

                    frame_id += 1;
                    fps_counter += 1;
                    let elapsed = fps_window_start.elapsed().as_secs_f32();
                    if elapsed >= 1.0 {
                        if let Ok(mut f) = dec_shared.fps.lock() {
                            *f = fps_counter as f32 / elapsed;
                        }
                        fps_counter = 0;
                        fps_window_start = Instant::now();
                    }

                    if let Ok(mut guard) = dec_shared.frame.lock() {
                        *guard = Some(VideoFrame {
                            width: tw,
                            height: th,
                            rgba: Arc::new(rgba),
                            frame_id,
                        });
                    }
                    dec_ctx.request_repaint();
                }
                Ok(None) => {
                    packets_since_last_frame += 1;
                    // If hardware decoder stalls for >50 packets / 3s without outputting a frame,
                    // automatically fall back to pure software decoding.
                    if decoder.is_hw()
                        && packets_since_last_frame >= 50
                        && last_frame_time.elapsed() >= Duration::from_secs(3)
                    {
                        log_stream(
                            &dec_cam_name,
                            &format!(
                                "HW decoder ({}) stalled ({} packets without output); falling back to SW",
                                decoder.hw_label(),
                                packets_since_last_frame
                            ),
                        );
                        if let Ok(sw_dec) =
                            NativeVideoDecoder::new_software(codec_id, &dec_extradata, tw, th)
                        {
                            decoder = sw_dec;
                            packets_since_last_frame = 0;
                            if let Ok(mut t) = dec_shared.transport.lock() {
                                *t = format!("{dec_transport} • SW");
                            }
                        }
                    }
                }
                Err(e) => {
                    log_stream(&dec_cam_name, &format!("Decoder error: {e}"));
                }
            }
        }
    });

    let mut received_any_video = false;
    let mut loop_err: Option<String> = None;
    let mut dropped_packets: u64 = 0;

    while !stop_flag.load(Ordering::SeqCst) {
        let item = tokio::select! {
            _ = stop_notify.notified() => break,
            res = tokio::time::timeout(Duration::from_secs(12), demuxed.next()) => {
                match res {
                    Ok(Some(Ok(item))) => item,
                    Ok(Some(Err(e))) => {
                        loop_err = Some(format!("RTSP stream error: {e}"));
                        break;
                    }
                    Ok(None) => {
                        loop_err = Some("RTSP stream ended".to_string());
                        break;
                    }
                    Err(_) => {
                        loop_err = Some("RTSP stream timeout (no packets for 12s)".to_string());
                        break;
                    }
                }
            }
        };

        if let CodecItem::VideoFrame(vf) = item {
            received_any_video = true;
            if pkt_tx.try_send(vf.data().to_vec()).is_err() {
                dropped_packets += 1;
                if dropped_packets % 25 == 1 {
                    log_stream(cam_name, &format!("Decode queue full (dropped={dropped_packets})"));
                }
            }
        }
    }

    drop(pkt_tx);
    let _ = decode_thread.join();

    if let Some(err) = loop_err {
        Err((err, received_any_video))
    } else {
        Ok(())
    }
}

/// In-process libavcodec decoder with D3D11VA / NVDEC hardware acceleration and automatic software fallback.
struct NativeVideoDecoder {
    decoder: ffmpeg_next::decoder::Video,
    hw_pix_fmt: Option<ffi::AVPixelFormat>,
    hw_name: &'static str,
    sws: Option<SwsContext>,
    sws_src_fmt: Option<Pixel>,
    sws_src_size: (u32, u32),
    rgba_frame: Option<FfmpegVideoFrame>,
    target_w: u32,
    target_h: u32,
}

unsafe impl Send for NativeVideoDecoder {}

impl NativeVideoDecoder {
    fn new(
        codec_id: ffmpeg_next::codec::Id,
        extradata: &[u8],
        target_w: u32,
        target_h: u32,
    ) -> Result<Self, String> {
        // Try hardware-accelerated devices first (D3D11VA, then CUDA/NVDEC), then software fallback.
        let candidates: [Option<(ffi::AVHWDeviceType, ffi::AVPixelFormat, &'static str)>; 3] = [
            Some((
                ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA,
                ffi::AVPixelFormat::AV_PIX_FMT_D3D11,
                "D3D11VA",
            )),
            Some((
                ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA,
                ffi::AVPixelFormat::AV_PIX_FMT_CUDA,
                "NVDEC",
            )),
            None,
        ];

        let mut last_err = String::new();
        for cand in candidates {
            match Self::try_open(codec_id, extradata, target_w, target_h, cand) {
                Ok(dec) => return Ok(dec),
                Err(e) => last_err = e,
            }
        }

        Err(format!("Failed to open video decoder: {last_err}"))
    }

    fn new_software(
        codec_id: ffmpeg_next::codec::Id,
        extradata: &[u8],
        target_w: u32,
        target_h: u32,
    ) -> Result<Self, String> {
        Self::try_open(codec_id, extradata, target_w, target_h, None)
    }

    fn try_open(
        codec_id: ffmpeg_next::codec::Id,
        extradata: &[u8],
        target_w: u32,
        target_h: u32,
        hw: Option<(ffi::AVHWDeviceType, ffi::AVPixelFormat, &'static str)>,
    ) -> Result<Self, String> {
        let codec = ffmpeg_next::decoder::find(codec_id)
            .ok_or_else(|| format!("Codec {codec_id:?} not found"))?;
        let mut ctx = ffmpeg_next::codec::context::Context::new_with_codec(codec);

        unsafe {
            let av_ctx = ctx.as_mut_ptr();
            (*av_ctx).flags |= ffi::AV_CODEC_FLAG_LOW_DELAY as i32;

            if !extradata.is_empty() {
                let buf = ffi::av_mallocz(extradata.len() + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize);
                if !buf.is_null() {
                    std::ptr::copy_nonoverlapping(extradata.as_ptr(), buf as *mut u8, extradata.len());
                    (*av_ctx).extradata = buf as *mut u8;
                    (*av_ctx).extradata_size = extradata.len() as i32;
                }
            }

            if let Some((hw_type, _, _)) = hw {
                let mut hw_device_ctx: *mut ffi::AVBufferRef = std::ptr::null_mut();
                let rc = ffi::av_hwdevice_ctx_create(
                    &mut hw_device_ctx,
                    hw_type,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    0,
                );
                if rc < 0 || hw_device_ctx.is_null() {
                    return Err(format!("av_hwdevice_ctx_create failed ({rc})"));
                }
                (*av_ctx).hw_device_ctx = hw_device_ctx;
            }
        }

        let decoder = ctx
            .decoder()
            .video()
            .map_err(|e| format!("Failed to open decoder: {e}"))?;

        Ok(Self {
            decoder,
            hw_pix_fmt: hw.map(|(_, fmt, _)| fmt),
            hw_name: hw.map(|(_, _, name)| name).unwrap_or("SW"),
            sws: None,
            sws_src_fmt: None,
            sws_src_size: (0, 0),
            rgba_frame: None,
            target_w,
            target_h,
        })
    }

    fn is_hw(&self) -> bool {
        self.hw_pix_fmt.is_some()
    }

    fn hw_label(&self) -> &'static str {
        self.hw_name
    }

    fn decode_packet(
        &mut self,
        data: &[u8],
        target_w: u32,
        target_h: u32,
        convert_rgba: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        self.target_w = target_w;
        self.target_h = target_h;
        let packet = ffmpeg_next::Packet::copy(data);
        if self.decoder.send_packet(&packet).is_err() {
            // Skip corrupted/incomplete packets gracefully without tearing down the RTSP session
            return Ok(None);
        }

        let mut decoded = FfmpegVideoFrame::empty();
        let mut latest_rgba: Option<Vec<u8>> = None;

        // Drain all available decoded frames so the decoder never lags behind
        while self.decoder.receive_frame(&mut decoded).is_ok() {
            if !convert_rgba {
                continue;
            }
            let mut sw_frame = FfmpegVideoFrame::empty();
            let frame_ref: &FfmpegVideoFrame = unsafe {
                let raw_fmt = (*decoded.as_ptr()).format;
                if let Some(hw_fmt) = self.hw_pix_fmt {
                    if raw_fmt == hw_fmt as i32 {
                        let rc = ffi::av_hwframe_transfer_data(
                            sw_frame.as_mut_ptr(),
                            decoded.as_ptr(),
                            0,
                        );
                        if rc < 0 {
                            continue;
                        }
                        &sw_frame
                    } else {
                        &decoded
                    }
                } else {
                    &decoded
                }
            };

            let src_w = frame_ref.width();
            let src_h = frame_ref.height();
            let src_fmt = frame_ref.format();
            if src_w == 0 || src_h == 0 {
                continue;
            }

            if self.sws.is_none()
                || self.sws_src_fmt != Some(src_fmt)
                || self.sws_src_size != (src_w, src_h)
                || self.sws.as_ref().map(|s| (s.output().width, s.output().height))
                    != Some((self.target_w, self.target_h))
            {
                let sws = SwsContext::get(
                    src_fmt,
                    src_w,
                    src_h,
                    Pixel::RGBA,
                    self.target_w,
                    self.target_h,
                    SwsFlags::BILINEAR,
                )
                .map_err(|e| format!("SwsContext error: {e}"))?;
                self.sws = Some(sws);
                self.sws_src_fmt = Some(src_fmt);
                self.sws_src_size = (src_w, src_h);
            }

            let needs_new_buf = self
                .rgba_frame
                .as_ref()
                .is_none_or(|f| f.width() != self.target_w || f.height() != self.target_h);
            if needs_new_buf {
                self.rgba_frame =
                    Some(FfmpegVideoFrame::new(Pixel::RGBA, self.target_w, self.target_h));
            }
            let rgba_frame = self.rgba_frame.as_mut().unwrap();
            self.sws
                .as_mut()
                .unwrap()
                .run(frame_ref, rgba_frame)
                .map_err(|e| format!("SwScale run error: {e}"))?;

            let stride = rgba_frame.stride(0);
            let row_bytes = (self.target_w * 4) as usize;
            let data = rgba_frame.data(0);
            let mut out = vec![0u8; row_bytes * (self.target_h as usize)];

            let out_len = out.len();
            if stride == row_bytes {
                out.copy_from_slice(&data[..out_len]);
            } else {
                for y in 0..self.target_h as usize {
                    let src_off = y * stride;
                    let dst_off = y * row_bytes;
                    out[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&data[src_off..src_off + row_bytes]);
                }
            }
            latest_rgba = Some(out);
        }

        Ok(latest_rgba)
    }
}
