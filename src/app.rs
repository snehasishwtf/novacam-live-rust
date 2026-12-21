use crate::config::{extract_rtsp_host, AppConfig, CameraConfig, GridLayout, StreamQuality};
use crate::load_icon_rgba;
use crate::stream::{StreamManager, StreamStatus};
use chrono::Local;
use eframe::egui::{self, Color32, Margin, Pos2, Rect, RichText, Rounding, Stroke, Vec2};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Instant;

// Obsidian / Zinc color palette
const BG_GRID: Color32 = Color32::from_rgb(0, 0, 0); // #000000
const BG_CHROME: Color32 = Color32::from_rgb(13, 14, 17); // #0D0E11
const BG_SURFACE: Color32 = Color32::from_rgb(17, 18, 22); // #111216
const BG_ROW: Color32 = Color32::from_rgb(22, 24, 29); // #16181D
const BORDER_HAIRLINE: Color32 = Color32::from_rgb(34, 36, 42); // #22242A
const BORDER_CARD: Color32 = Color32::from_rgb(38, 40, 46); // #26282E
const ACCENT_BLUE: Color32 = Color32::from_rgb(37, 99, 235); // #2563EB
const ACCENT_BLUE_BRIGHT: Color32 = Color32::from_rgb(59, 130, 246); // #3B82F6
const EMERALD: Color32 = Color32::from_rgb(34, 197, 94); // #22C55E
const STATUS_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
const STATUS_RED: Color32 = Color32::from_rgb(239, 68, 68);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(244, 244, 245);
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 155, 168);

const GLASS_PILL_BG: Color32 = Color32::from_rgba_premultiplied(10, 10, 12, 184);
const GLASS_PILL_BORDER: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 30);

struct TextureEntry {
    handle: egui::TextureHandle,
    last_frame_id: u64,
}

#[derive(Default, Clone)]
struct ZoomPanState {
    zoom: f32,
    pan: Vec2,
}

impl ZoomPanState {
    fn new() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
        }
    }
}

struct CameraFormState {
    open: bool,
    editing_id: Option<String>,
    name: String,
    rtsp_url: String,
    group: String,
    is_mock: bool,
    use_master_ip: bool,
    show_url: bool,
    error: Option<String>,
}

impl Default for CameraFormState {
    fn default() -> Self {
        Self {
            open: false,
            editing_id: None,
            name: String::new(),
            rtsp_url: String::new(),
            group: String::new(),
            is_mock: false,
            use_master_ip: false,
            show_url: false,
            error: None,
        }
    }
}

struct ProcessMetrics {
    cpu_pct: f32,
    ram_mb: f32,
    last_sample: Instant,
    prev_proc_time: u64,
    prev_wall_time: Instant,
}

impl Default for ProcessMetrics {
    fn default() -> Self {
        Self {
            cpu_pct: 0.0,
            ram_mb: 0.0,
            last_sample: Instant::now() - std::time::Duration::from_secs(5),
            prev_proc_time: 0,
            prev_wall_time: Instant::now(),
        }
    }
}

impl ProcessMetrics {
    fn update_if_due(&mut self) {
        if self.last_sample.elapsed().as_secs_f32() < 2.0 {
            return;
        }
        self.last_sample = Instant::now();
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Foundation::FILETIME;
            use windows_sys::Win32::System::ProcessStatus::{
                GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
            };
            use windows_sys::Win32::System::Threading::{
                GetCurrentProcess, GetProcessTimes,
            };

            let handle = GetCurrentProcess();
            let mut mem: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            if GetProcessMemoryInfo(
                handle,
                &mut mem,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ) != 0
            {
                self.ram_mb = mem.WorkingSetSize as f32 / (1024.0 * 1024.0);
            }

            let mut creation: FILETIME = std::mem::zeroed();
            let mut exit: FILETIME = std::mem::zeroed();
            let mut kernel: FILETIME = std::mem::zeroed();
            let mut user: FILETIME = std::mem::zeroed();
            if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
                let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
                let total = k + u;
                let wall_s = self.prev_wall_time.elapsed().as_secs_f32().max(0.001);
                if self.prev_proc_time > 0 && total >= self.prev_proc_time {
                    let proc_s = (total - self.prev_proc_time) as f32 / 10_000_000.0;
                    let cores = std::thread::available_parallelism()
                        .map(|n| n.get() as f32)
                        .unwrap_or(1.0);
                    self.cpu_pct = ((proc_s / (wall_s * cores)) * 100.0).clamp(0.0, 100.0);
                }
                self.prev_proc_time = total;
                self.prev_wall_time = Instant::now();
            }
        }
    }
}

pub struct NovaCamApp {
    config: AppConfig,
    streams: StreamManager,
    textures: HashMap<String, TextureEntry>,
    app_icon_tex: Option<egui::TextureHandle>,
    zoom_pan: HashMap<String, ZoomPanState>,
    fullscreen_cam_id: Option<String>,
    is_app_fullscreen: bool,
    camera_form: CameraFormState,
    settings_open: bool,
    status_toast: Option<(String, Instant)>,
    drag_source_slot: Option<usize>,
    search_query: String,
    focus_search: bool,
    selected_zone: String,
    muted: bool,
    metrics: ProcessMetrics,
    master_ip_input: String,
    master_ip_status: Option<(String, bool)>,
    settings_win_dirty: bool,
}

impl NovaCamApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_theme(&cc.egui_ctx);
        let mut config = AppConfig::load();
        config.auto_assign_slots();
        let master_ip_input = if !config.master_ip.trim().is_empty() {
            config.master_ip.clone()
        } else {
            config.detect_common_host().unwrap_or_default()
        };
        let streams = StreamManager::new(&config.ffmpeg_path);

        let app_icon_tex = load_icon_rgba(48).map(|(rgba, w, h)| {
            let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            cc.egui_ctx
                .load_texture("novacam-header-icon", image, egui::TextureOptions::LINEAR)
        });

        Self {
            config,
            streams,
            textures: HashMap::new(),
            app_icon_tex,
            zoom_pan: HashMap::new(),
            fullscreen_cam_id: None,
            is_app_fullscreen: false,
            camera_form: CameraFormState::default(),
            settings_open: false,
            status_toast: None,
            drag_source_slot: None,
            search_query: String::new(),
            focus_search: false,
            selected_zone: "ALL".to_string(),
            muted: true,
            metrics: ProcessMetrics::default(),
            master_ip_input,
            master_ip_status: None,
            settings_win_dirty: false,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now()));
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.show_toast(format!("Failed to save config: {e}"));
        }
    }

    fn active_camera_ids(&self) -> Vec<Option<String>> {
        let count = self.config.layout.slots();
        let mut ids: Vec<Option<String>> = self
            .config
            .slot_assignments
            .iter()
            .take(count)
            .cloned()
            .collect();

        if let Some(ref fs_id) = self.fullscreen_cam_id {
            if self.config.cameras.iter().any(|c| &c.id == fs_id)
                && !ids.iter().any(|id| id.as_deref() == Some(fs_id.as_str()))
            {
                ids.push(Some(fs_id.clone()));
            }
        }
        ids
    }

    fn sync_streams(&mut self, ctx: &egui::Context) {
        let active_ids = self.active_camera_ids();
        let active_cams: Vec<&CameraConfig> = active_ids
            .iter()
            .filter_map(|opt_id| {
                let id = opt_id.as_ref()?;
                self.config.cameras.iter().find(|c| &c.id == id)
            })
            .collect();

        let effective_quality = match self.config.quality {
            StreamQuality::Balanced => match self.config.layout {
                GridLayout::OneByOne => StreamQuality::Hd,
                GridLayout::TwoByTwo | GridLayout::Spotlight => StreamQuality::Balanced,
                GridLayout::ThreeByThree => StreamQuality::Low,
            },
            other => other,
        };

        let hd_target_id = if self.fullscreen_cam_id.is_some() {
            self.fullscreen_cam_id.as_deref()
        } else if self.config.layout == GridLayout::Spotlight {
            self.config
                .slot_assignments
                .first()
                .and_then(|s| s.as_deref())
        } else {
            None
        };

        self.streams
            .sync_visible_cameras(&active_cams, effective_quality, hd_target_id, ctx);

        for cam in active_cams {
            let last_id = self
                .textures
                .get(&cam.id)
                .map(|t| t.last_frame_id)
                .unwrap_or(0);
            if let Some(frame) = self.streams.take_new_frame(&cam.id, last_id) {
                let color_image = egui::ColorImage::from_rgba_unmultiplied(
                    [frame.width as usize, frame.height as usize],
                    &frame.rgba,
                );
                if let Some(entry) = self.textures.get_mut(&cam.id) {
                    entry
                        .handle
                        .set(color_image, egui::TextureOptions::LINEAR);
                    entry.last_frame_id = frame.frame_id;
                } else {
                    let handle = ctx.load_texture(
                        format!("cam-tex-{}", cam.id),
                        color_image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.textures.insert(
                        cam.id.clone(),
                        TextureEntry {
                            handle,
                            last_frame_id: frame.frame_id,
                        },
                    );
                }
            }
        }
    }

    fn open_add_camera(&mut self) {
        self.camera_form = CameraFormState {
            open: true,
            editing_id: None,
            name: String::new(),
            rtsp_url: self.config.default_base_url.clone(),
            group: String::new(),
            is_mock: false,
            use_master_ip: false,
            show_url: true,
            error: None,
        };
    }

    fn open_edit_camera(&mut self, cam: &CameraConfig) {
        self.camera_form = CameraFormState {
            open: true,
            editing_id: Some(cam.id.clone()),
            name: cam.name.clone(),
            rtsp_url: cam.rtsp_url.clone(),
            group: cam.group.clone(),
            is_mock: cam.is_mock,
            use_master_ip: cam.use_master_ip,
            show_url: false,
            error: None,
        };
    }

    fn delete_camera(&mut self, id: &str) {
        self.config.cameras.retain(|c| c.id != id);
        for slot in &mut self.config.slot_assignments {
            if slot.as_deref() == Some(id) {
                *slot = None;
            }
        }
        if self.fullscreen_cam_id.as_deref() == Some(id) {
            self.fullscreen_cam_id = None;
        }
        self.textures.remove(id);
        self.zoom_pan.remove(id);
        self.save_config();
    }

    fn step_fullscreen(&mut self, delta: isize) {
        let Some(ref current) = self.fullscreen_cam_id else {
            return;
        };
        let ids: Vec<String> = self.config.cameras.iter().map(|c| c.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        if let Some(idx) = ids.iter().position(|id| id == current) {
            let next_idx = ((idx as isize + delta).rem_euclid(ids.len() as isize)) as usize;
            self.fullscreen_cam_id = Some(ids[next_idx].clone());
        }
    }

    fn save_snapshot(&mut self, cam: &CameraConfig) {
        let Some(frame) = self.streams.latest_frame(&cam.id) else {
            self.show_toast("No video frame available yet to snapshot");
            return;
        };
        let timestamp = Local::now().format("%Y%m%d_%H%M%S");
        let safe_name: String = cam
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let default_filename = format!("{safe_name}_{timestamp}.png");

        let mut dialog = rfd::FileDialog::new()
            .set_file_name(&default_filename)
            .add_filter("PNG Image", &["png"]);
        if let Some(pics) =
            directories::UserDirs::new().and_then(|u| u.picture_dir().map(|p| p.to_path_buf()))
        {
            dialog = dialog.set_directory(pics);
        }

        if let Some(path) = dialog.save_file() {
            match image::save_buffer(
                &path,
                &frame.rgba,
                frame.width,
                frame.height,
                image::ColorType::Rgba8,
            ) {
                Ok(()) => self.show_toast(format!("Snapshot saved to {}", path.display())),
                Err(e) => self.show_toast(format!("Snapshot failed: {e}")),
            }
        }
    }

    fn snapshot_all(&mut self) {
        let timestamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let mut saved = 0usize;
        for cam in &self.config.cameras {
            if let Some(frame) = self.streams.latest_frame(&cam.id) {
                let safe_name: String = cam
                    .name
                    .chars()
                    .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                    .collect();
                let path = folder.join(format!("{safe_name}_{timestamp}.png"));
                if image::save_buffer(
                    &path,
                    &frame.rgba,
                    frame.width,
                    frame.height,
                    image::ColorType::Rgba8,
                )
                .is_ok()
                {
                    saved += 1;
                }
            }
        }
        self.show_toast(format!("Saved {saved} snapshot(s) to {}", folder.display()));
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.key_pressed(egui::Key::F11) {
                self.is_app_fullscreen = !self.is_app_fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_app_fullscreen));
            }
            if self.fullscreen_cam_id.is_some() {
                if i.key_pressed(egui::Key::Escape) {
                    self.fullscreen_cam_id = None;
                } else if i.key_pressed(egui::Key::ArrowRight) {
                    self.step_fullscreen(1);
                } else if i.key_pressed(egui::Key::ArrowLeft) {
                    self.step_fullscreen(-1);
                }
            }
        });
    }

    fn handle_frameless_resize(&self, ctx: &egui::Context) {
        if self.is_app_fullscreen {
            return;
        }
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if is_max {
            return;
        }
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let rect = ctx.screen_rect();
        let edge = 5.0_f32;
        let left = pos.x <= rect.left() + edge;
        let right = pos.x >= rect.right() - edge;
        let top = pos.y <= rect.top() + edge;
        let bottom = pos.y >= rect.bottom() - edge;

        let dir = match (left, right, top, bottom) {
            (true, false, true, false) => Some(egui::ResizeDirection::NorthWest),
            (false, true, true, false) => Some(egui::ResizeDirection::NorthEast),
            (true, false, false, true) => Some(egui::ResizeDirection::SouthWest),
            (false, true, false, true) => Some(egui::ResizeDirection::SouthEast),
            (true, false, false, false) => Some(egui::ResizeDirection::West),
            (false, true, false, false) => Some(egui::ResizeDirection::East),
            (false, false, true, false) => Some(egui::ResizeDirection::North),
            (false, false, false, true) => Some(egui::ResizeDirection::South),
            _ => None,
        };

        if let Some(d) = dir {
            let cursor = match d {
                egui::ResizeDirection::North | egui::ResizeDirection::South => {
                    egui::CursorIcon::ResizeVertical
                }
                egui::ResizeDirection::East | egui::ResizeDirection::West => {
                    egui::CursorIcon::ResizeHorizontal
                }
                egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => {
                    egui::CursorIcon::ResizeNwSe
                }
                egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => {
                    egui::CursorIcon::ResizeNeSw
                }
            };
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
            }
        }
    }

    fn render_top_navbar(&mut self, ctx: &egui::Context) {
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        egui::TopBottomPanel::top("navbar")
            .exact_height(48.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_CHROME)
                    .inner_margin(Margin::symmetric(12.0, 6.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE)),
            )
            .show(ctx, |ui| {
                // Allow dragging the frameless window from empty header space
                let header_rect = ui.max_rect();
                let drag_resp = ui.interact(
                    header_rect,
                    ui.id().with("titlebar_drag"),
                    egui::Sense::click_and_drag(),
                );
                if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag_resp.double_clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
                }

                ui.horizontal_centered(|ui| {
                    // LEFT: Sidebar toggle, icon, title, Live pill, subtitle
                    let toggle_icon = if self.config.sidebar_collapsed {
                        "☰"
                    } else {
                        "◧"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(toggle_icon).size(14.0).color(TEXT_MUTED),
                            )
                            .fill(BG_ROW)
                            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                            .rounding(Rounding::same(6.0))
                            .min_size(Vec2::new(28.0, 28.0)),
                        )
                        .on_hover_text("Toggle Sidebar")
                        .clicked()
                    {
                        self.config.sidebar_collapsed = !self.config.sidebar_collapsed;
                        self.save_config();
                    }

                    ui.add_space(6.0);
                    if let Some(ref tex) = self.app_icon_tex {
                        ui.image((tex.id(), Vec2::splat(20.0)));
                    }
                    ui.label(
                        RichText::new("NovaCam Live")
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );

                    // Emerald "Live" badge pill
                    egui::Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(34, 197, 94, 34))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(34, 197, 94, 95),
                        ))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(8.0, 2.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let (dot_r, _) =
                                    ui.allocate_exact_size(Vec2::splat(6.0), egui::Sense::hover());
                                ui.painter().circle_filled(dot_r.center(), 3.0, EMERALD);
                                ui.label(RichText::new("Live").size(11.0).strong().color(EMERALD));
                            });
                        });

                    ui.label(
                        RichText::new("Native Rust NVR")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );

                    // CENTER: Segmented zone/group filter pills
                    ui.add_space(14.0);
                    let mut groups: BTreeSet<String> = BTreeSet::new();
                    for c in &self.config.cameras {
                        if !c.group.trim().is_empty() {
                            groups.insert(c.group.trim().to_string());
                        }
                    }

                    egui::Frame::none()
                        .fill(BG_SURFACE)
                        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .rounding(Rounding::same(7.0))
                        .inner_margin(Margin::same(3.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                let all_active = self.selected_zone == "ALL";
                                let all_label =
                                    format!("All Cameras ({})", self.config.cameras.len());
                                if ui
                                    .add(segmented_pill(&all_label, all_active, 24.0))
                                    .clicked()
                                {
                                    self.selected_zone = "ALL".to_string();
                                }

                                let live_count = self
                                    .config
                                    .cameras
                                    .iter()
                                    .filter(|c| {
                                        self.streams
                                            .get_info(&c.id)
                                            .is_some_and(|i| i.status == StreamStatus::Live)
                                    })
                                    .count();
                                let live_active = self.selected_zone == "LIVE";
                                if ui
                                    .add(segmented_pill(
                                        &format!("Online ({live_count})"),
                                        live_active,
                                        24.0,
                                    ))
                                    .clicked()
                                {
                                    self.selected_zone = "LIVE".to_string();
                                }

                                for grp in groups {
                                    let active = self.selected_zone == grp;
                                    if ui.add(segmented_pill(&grp, active, 24.0)).clicked() {
                                        self.selected_zone = grp;
                                    }
                                }
                            });
                        });

                    // RIGHT: Clock + Action icons + Window Chrome controls
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;

                        // Close
                        if draw_window_control_btn(ui, WindowControlKind::Close)
                            .on_hover_text("Close")
                            .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }

                        // Maximize / Restore
                        if draw_window_control_btn(
                            ui,
                            WindowControlKind::Maximize { is_maximized },
                        )
                        .on_hover_text(if is_maximized { "Restore" } else { "Maximize" })
                        .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
                        }

                        // Minimize
                        if draw_window_control_btn(ui, WindowControlKind::Minimize)
                            .on_hover_text("Minimize")
                            .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }

                        ui.add_space(4.0);

                        // App Fullscreen
                        if ui
                            .add(header_icon_btn("⛶", self.is_app_fullscreen))
                            .on_hover_text("Toggle Fullscreen (F11)")
                            .clicked()
                        {
                            self.is_app_fullscreen = !self.is_app_fullscreen;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                self.is_app_fullscreen,
                            ));
                        }

                        // Settings
                        if ui
                            .add(header_icon_btn("⚙", self.settings_open))
                            .on_hover_text("Settings & Config")
                            .clicked()
                        {
                            self.settings_open = !self.settings_open;
                        }

                        // Snapshot All
                        if ui
                            .add(header_icon_btn("📷", false))
                            .on_hover_text("Snapshot All Live Cameras")
                            .clicked()
                        {
                            self.snapshot_all();
                        }

                        // Mute / Unmute
                        let mute_icon = if self.muted { "🔇" } else { "🔊" };
                        if ui
                            .add(header_icon_btn(mute_icon, !self.muted))
                            .on_hover_text(if self.muted {
                                "Audio Muted (click to toggle)"
                            } else {
                                "Audio Enabled"
                            })
                            .clicked()
                        {
                            self.muted = !self.muted;
                        }

                        // Search focus
                        if ui
                            .add(header_icon_btn("🔍", false))
                            .on_hover_text("Filter Cameras")
                            .clicked()
                        {
                            self.config.sidebar_collapsed = false;
                            self.focus_search = true;
                        }

                        ui.add_space(6.0);
                        let now = Local::now().format("%H:%M:%S").to_string();
                        ui.label(
                            RichText::new(now)
                                .size(13.0)
                                .monospace()
                                .color(TEXT_PRIMARY),
                        );
                    });
                });
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        if self.config.sidebar_collapsed {
            return;
        }

        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(276.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_CHROME)
                    .inner_margin(Margin::same(12.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE)),
            )
            .show(ctx, |ui| {
                // Top search input
                let search_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.search_query)
                        .hint_text("Filter cameras...")
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10.0, 7.0)),
                );
                if self.focus_search {
                    search_resp.request_focus();
                    self.focus_search = false;
                }

                ui.add_space(12.0);

                // VIEW GRID LAYOUT segmented control
                ui.label(
                    RichText::new("VIEW GRID LAYOUT")
                        .size(10.5)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.add_space(5.0);
                egui::Frame::none()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .rounding(Rounding::same(7.0))
                    .inner_margin(Margin::same(3.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let layouts = [
                                GridLayout::OneByOne,
                                GridLayout::TwoByTwo,
                                GridLayout::ThreeByThree,
                                GridLayout::Spotlight,
                            ];
                            let w = (ui.available_width() - 9.0) / 4.0;
                            for layout in layouts {
                                let active = self.config.layout == layout
                                    && self.fullscreen_cam_id.is_none();
                                let btn = egui::Button::new(
                                    RichText::new(layout.label())
                                        .size(12.0)
                                        .strong()
                                        .color(if active { Color32::WHITE } else { TEXT_MUTED }),
                                )
                                .fill(if active { ACCENT_BLUE } else { Color32::TRANSPARENT })
                                .stroke(Stroke::NONE)
                                .rounding(Rounding::same(5.0))
                                .min_size(Vec2::new(w, 28.0));
                                if ui.add(btn).clicked() {
                                    self.fullscreen_cam_id = None;
                                    self.config.layout = layout;
                                    self.config.auto_assign_slots();
                                    self.save_config();
                                }
                            }
                        });
                    });

                ui.add_space(12.0);

                // STREAM QUALITY segmented control (SD, HD, Auto)
                ui.label(
                    RichText::new("STREAM QUALITY")
                        .size(10.5)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.add_space(5.0);
                egui::Frame::none()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .rounding(Rounding::same(7.0))
                    .inner_margin(Margin::same(3.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let qualities = [
                                (StreamQuality::Low, "SD"),
                                (StreamQuality::Hd, "HD"),
                                (StreamQuality::Balanced, "Auto"),
                            ];
                            let w = (ui.available_width() - 6.0) / 3.0;
                            for (q, label) in qualities {
                                let active = self.config.quality == q;
                                let btn = egui::Button::new(
                                    RichText::new(label)
                                        .size(12.0)
                                        .strong()
                                        .color(if active { Color32::WHITE } else { TEXT_MUTED }),
                                )
                                .fill(if active { ACCENT_BLUE } else { Color32::TRANSPARENT })
                                .stroke(Stroke::NONE)
                                .rounding(Rounding::same(5.0))
                                .min_size(Vec2::new(w, 28.0));
                                if ui.add(btn).clicked() {
                                    self.config.quality = q;
                                    self.save_config();
                                }
                            }
                        });
                    });

                ui.add_space(14.0);

                // CAMERAS section header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("CAMERAS")
                            .size(10.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let add_btn = egui::Button::new(
                            RichText::new("+").size(14.0).strong().color(Color32::WHITE),
                        )
                        .fill(ACCENT_BLUE)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::new(24.0, 24.0));
                        if ui.add(add_btn).on_hover_text("Add Camera").clicked() {
                            self.open_add_camera();
                        }
                    });
                });
                ui.add_space(6.0);

                // Filtered camera list
                let mut edit_target: Option<CameraConfig> = None;
                let mut delete_target: Option<String> = None;
                let mut focus_target: Option<String> = None;
                let mut restart_target: Option<CameraConfig> = None;

                let q_lower = self.search_query.trim().to_lowercase();
                let avail_height = ui.available_height() - 86.0;
                egui::ScrollArea::vertical()
                    .max_height(avail_height.max(120.0))
                    .show(ui, |ui| {
                        let filtered: Vec<CameraConfig> = self
                            .config
                            .cameras
                            .iter()
                            .filter(|cam| {
                                let matches_search = q_lower.is_empty()
                                    || cam.name.to_lowercase().contains(&q_lower);
                                let matches_zone = match self.selected_zone.as_str() {
                                    "ALL" => true,
                                    "LIVE" => self
                                        .streams
                                        .get_info(&cam.id)
                                        .is_some_and(|i| i.status == StreamStatus::Live),
                                    grp => cam.group.trim() == grp,
                                };
                                matches_search && matches_zone
                            })
                            .cloned()
                            .collect();

                        if filtered.is_empty() {
                            ui.add_space(16.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("No matching cameras.")
                                        .size(12.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                        }

                        for cam in filtered {
                            let info = self.streams.get_info(&cam.id);
                            let (dot_color, fps_badge) = match info {
                                Some(i) => {
                                    let c = match i.status {
                                        StreamStatus::Live => EMERALD,
                                        StreamStatus::Connecting | StreamStatus::Reconnecting => {
                                            STATUS_AMBER
                                        }
                                        StreamStatus::Error(_) => STATUS_RED,
                                    };
                                    let fps_str = if i.fps > 0.5 {
                                        format!("{:.0} FPS", i.fps)
                                    } else {
                                        "-- FPS".to_string()
                                    };
                                    (c, fps_str)
                                }
                                None => (Color32::from_rgb(82, 88, 102), "IDLE".to_string()),
                            };

                            let is_focused =
                                self.fullscreen_cam_id.as_deref() == Some(cam.id.as_str());
                            let row_border = if is_focused {
                                ACCENT_BLUE_BRIGHT
                            } else {
                                BORDER_HAIRLINE
                            };

                            let row_resp = egui::Frame::none()
                                .fill(BG_ROW)
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::symmetric(10.0, 8.0))
                                .stroke(Stroke::new(1.0_f32, row_border))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let (rect, _) = ui.allocate_exact_size(
                                            Vec2::splat(8.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter()
                                            .circle_filled(rect.center(), 3.8, dot_color);

                                        let name_resp = ui.add(
                                            egui::Button::new(
                                                RichText::new(&cam.name)
                                                    .size(12.5)
                                                    .color(TEXT_PRIMARY),
                                            )
                                            .frame(false),
                                        );
                                        if name_resp.clicked() {
                                            focus_target = Some(cam.id.clone());
                                        }

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                egui::Frame::none()
                                                    .fill(BG_SURFACE)
                                                    .rounding(Rounding::same(4.0))
                                                    .inner_margin(Margin::symmetric(5.0, 2.0))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new(&fps_badge)
                                                                .size(10.5)
                                                                .monospace()
                                                                .color(TEXT_MUTED),
                                                        );
                                                    });
                                            },
                                        );
                                    });
                                })
                                .response;

                            row_resp.context_menu(|ui| {
                                if ui.button("⛶  Open Fullscreen").clicked() {
                                    focus_target = Some(cam.id.clone());
                                    ui.close_menu();
                                }
                                if ui.button("↻  Restart Stream").clicked() {
                                    restart_target = Some(cam.clone());
                                    ui.close_menu();
                                }
                                if ui.button("✎  Edit Camera").clicked() {
                                    edit_target = Some(cam.clone());
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui
                                    .button(RichText::new("🗑  Delete Camera").color(STATUS_RED))
                                    .clicked()
                                {
                                    delete_target = Some(cam.id.clone());
                                    ui.close_menu();
                                }
                            });

                            ui.add_space(5.0);
                        }
                    });

                if let Some(cam) = edit_target {
                    self.open_edit_camera(&cam);
                }
                if let Some(id) = delete_target {
                    self.delete_camera(&id);
                }
                if let Some(id) = focus_target {
                    self.fullscreen_cam_id = Some(id);
                }
                if let Some(cam) = restart_target {
                    self.streams.restart_camera(&cam, self.config.quality, ctx);
                }

                // Bottom footer: Active feeds, HW decode label, CPU% / RAM MB
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "CPU {:.1}%  •  RAM {:.0} MB",
                                self.metrics.cpu_pct, self.metrics.ram_mb
                            ))
                            .size(11.0)
                            .monospace()
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.label(
                        RichText::new("Rust + FFmpeg • Hardware Decoded (D3D11VA)")
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    egui::Frame::none()
                        .fill(BG_ROW)
                        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .rounding(Rounding::same(7.0))
                        .inner_margin(Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Active Feeds")
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} / {}",
                                                self.streams.active_count(),
                                                self.config.cameras.len()
                                            ))
                                            .size(12.0)
                                            .monospace()
                                            .strong()
                                            .color(EMERALD),
                                        );
                                    },
                                );
                            });
                        });
                });
            });
    }

    fn render_grid(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG_GRID)
                    .inner_margin(Margin::same(8.0)),
            )
            .show(ctx, |ui| {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));

                if let Some((ref msg, ts)) = self.status_toast {
                    if ts.elapsed().as_secs() < 5 {
                        ui.horizontal(|ui| {
                            egui::Frame::none()
                                .fill(ACCENT_BLUE)
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(12.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(msg).color(Color32::WHITE).size(12.0));
                                });
                        });
                        ui.add_space(6.0);
                    }
                }

                if let Some(fs_id) = self.fullscreen_cam_id.clone() {
                    let avail = ui.available_size();
                    self.render_camera_slot(ui, 0, Some(fs_id), avail, true);
                    return;
                }

                let spacing = 8.0_f32;
                let avail = ui.available_size();

                if self.config.layout == GridLayout::Spotlight {
                    // 1 + 5 Spotlight layout inside a 3x3 grid geometry:
                    // Slot 0 spans 2x2 top-left; Slots 1,2 stacked on right; Slots 3,4,5 across bottom.
                    let cell_w = ((avail.x - spacing * 2.0) / 3.0).max(120.0);
                    let cell_h = ((avail.y - spacing * 2.0) / 3.0).max(100.0);
                    let origin = ui.min_rect().min;

                    let hero_rect = Rect::from_min_size(
                        origin,
                        Vec2::new(cell_w * 2.0 + spacing, cell_h * 2.0 + spacing),
                    );
                    let slot_rects = [
                        hero_rect,
                        Rect::from_min_size(
                            origin + Vec2::new((cell_w + spacing) * 2.0, 0.0),
                            Vec2::new(cell_w, cell_h),
                        ),
                        Rect::from_min_size(
                            origin + Vec2::new((cell_w + spacing) * 2.0, cell_h + spacing),
                            Vec2::new(cell_w, cell_h),
                        ),
                        Rect::from_min_size(
                            origin + Vec2::new(0.0, (cell_h + spacing) * 2.0),
                            Vec2::new(cell_w, cell_h),
                        ),
                        Rect::from_min_size(
                            origin + Vec2::new(cell_w + spacing, (cell_h + spacing) * 2.0),
                            Vec2::new(cell_w, cell_h),
                        ),
                        Rect::from_min_size(
                            origin + Vec2::new((cell_w + spacing) * 2.0, (cell_h + spacing) * 2.0),
                            Vec2::new(cell_w, cell_h),
                        ),
                    ];

                    for (slot_idx, rect) in slot_rects.into_iter().enumerate() {
                        let cam_id = self
                            .config
                            .slot_assignments
                            .get(slot_idx)
                            .cloned()
                            .flatten();
                        let mut slot_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect)
                                .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        );
                        self.render_camera_slot(&mut slot_ui, slot_idx, cam_id, rect.size(), false);
                    }
                    ui.allocate_space(avail);
                    return;
                }

                let cols = self.config.layout.cols();
                let rows = cols;
                let cell_w = ((avail.x - spacing * (cols as f32 - 1.0)) / cols as f32).max(120.0);
                let cell_h = ((avail.y - spacing * (rows as f32 - 1.0)) / rows as f32).max(100.0);
                let cell_size = Vec2::new(cell_w, cell_h);

                for r in 0..rows {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = spacing;
                        for c in 0..cols {
                            let slot_idx = r * cols + c;
                            let cam_id = self
                                .config
                                .slot_assignments
                                .get(slot_idx)
                                .cloned()
                                .flatten();
                            self.render_camera_slot(ui, slot_idx, cam_id, cell_size, false);
                        }
                    });
                    if r + 1 < rows {
                        ui.add_space(spacing);
                    }
                }
            });
    }

    fn render_camera_slot(
        &mut self,
        ui: &mut egui::Ui,
        slot_idx: usize,
        cam_id: Option<String>,
        size: Vec2,
        is_fullscreen: bool,
    ) {
        let cam = cam_id
            .as_ref()
            .and_then(|id| self.config.cameras.iter().find(|c| &c.id == id))
            .cloned();

        let (card_rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());

        // Card background & 1px hairline border
        let painter = ui.painter();
        painter.rect_filled(card_rect, Rounding::same(9.0), BG_GRID);
        painter.rect_stroke(
            card_rect,
            Rounding::same(9.0),
            Stroke::new(1.0_f32, BORDER_CARD),
        );

        let Some(cam) = cam else {
            let mut empty_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(card_rect)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            empty_ui.add_space((size.y * 0.38).max(12.0));
            empty_ui.label(
                RichText::new(format!("Slot {} — Empty", slot_idx + 1))
                    .size(13.0)
                    .color(TEXT_MUTED),
            );
            if !self.config.cameras.is_empty() {
                empty_ui.add_space(6.0);
                let mut selected: Option<String> = None;
                egui::ComboBox::from_id_salt(format!("assign_slot_{slot_idx}"))
                    .selected_text("+ Assign Camera")
                    .show_ui(&mut empty_ui, |ui| {
                        for c in &self.config.cameras {
                            if ui.selectable_label(false, &c.name).clicked() {
                                selected = Some(c.id.clone());
                            }
                        }
                    });
                if let Some(id) = selected {
                    self.config.slot_assignments[slot_idx] = Some(id);
                    self.save_config();
                }
            }
            return;
        };

        // Edge-to-edge video viewport (inset 1px for the card border)
        let video_rect = card_rect.shrink(1.0);
        let video_resp = ui.interact(
            video_rect,
            ui.id().with(("video_viewport", slot_idx, &cam.id)),
            egui::Sense::click_and_drag(),
        );

        // Zoom & pan
        let zp = self
            .zoom_pan
            .entry(cam.id.clone())
            .or_insert_with(ZoomPanState::new);
        if video_resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.1 {
                let factor = if scroll > 0.0 { 1.12 } else { 0.89 };
                zp.zoom = (zp.zoom * factor).clamp(1.0, 5.0);
                if zp.zoom <= 1.02 {
                    zp.zoom = 1.0;
                    zp.pan = Vec2::ZERO;
                }
            }
        }
        if video_resp.dragged() && zp.zoom > 1.0 {
            zp.pan += video_resp.drag_delta();
        }
        if video_resp.double_clicked() {
            if zp.zoom > 1.0 {
                zp.zoom = 1.0;
                zp.pan = Vec2::ZERO;
            } else if !is_fullscreen {
                self.fullscreen_cam_id = Some(cam.id.clone());
            }
        }
        let zp_snapshot = zp.clone();

        // Draw video frame clipped to card
        let clipped = ui.painter().with_clip_rect(video_rect);
        if let Some(tex) = self.textures.get(&cam.id) {
            let tex_size = tex.handle.size_vec2();
            let scale = (video_rect.width() / tex_size.x).min(video_rect.height() / tex_size.y);
            let base_size = tex_size * scale;
            let zoomed_size = base_size * zp_snapshot.zoom;
            let center = video_rect.center() + zp_snapshot.pan;
            let draw_rect = Rect::from_center_size(center, zoomed_size);

            clipped.image(
                tex.handle.id(),
                draw_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            clipped.text(
                video_rect.center(),
                egui::Align2::CENTER_CENTER,
                if cam.rtsp_url.trim().is_empty() && !cam.is_mock {
                    "No RTSP URL configured"
                } else {
                    "Connecting..."
                },
                egui::FontId::proportional(13.5),
                TEXT_MUTED,
            );
        }

        // Top-left floating translucent glass pill: dot + name + [XX FPS]
        let info = self.streams.get_info(&cam.id);
        let (dot_color, badge_tag, transport_tip) = match info {
            Some(i) => {
                let c = match i.status {
                    StreamStatus::Live => EMERALD,
                    StreamStatus::Connecting | StreamStatus::Reconnecting => STATUS_AMBER,
                    StreamStatus::Error(_) => STATUS_RED,
                };
                let tag = if i.fps > 0.5 {
                    format!("[{:.0} FPS]", i.fps)
                } else {
                    match i.status {
                        StreamStatus::Connecting => "[CONNECTING]".to_string(),
                        StreamStatus::Reconnecting => "[RECONNECTING]".to_string(),
                        StreamStatus::Error(_) => "[ERROR]".to_string(),
                        StreamStatus::Live => "[LIVE]".to_string(),
                    }
                };
                (c, tag, i.transport)
            }
            None => (TEXT_MUTED, "[IDLE]".to_string(), String::new()),
        };

        let tl_rect = Rect::from_min_size(
            card_rect.left_top() + Vec2::new(10.0, 10.0),
            Vec2::new((card_rect.width() * 0.55).max(140.0), 26.0),
        );
        let mut tl_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(tl_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let tl_resp = egui::Frame::none()
            .fill(GLASS_PILL_BG)
            .stroke(Stroke::new(1.0_f32, GLASS_PILL_BORDER))
            .rounding(Rounding::same(6.0))
            .inner_margin(Margin::symmetric(8.0, 4.0))
            .show(&mut tl_ui, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dr, _) = ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                ui.painter().circle_filled(dr.center(), 3.5, dot_color);
                ui.label(
                    RichText::new(&cam.name)
                        .size(12.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new(&badge_tag)
                        .size(11.0)
                        .monospace()
                        .color(TEXT_MUTED),
                );
            })
            .response;
        if !transport_tip.is_empty() {
            tl_resp.on_hover_text(transport_tip);
        }

        // Top-right floating translucent glass action bar
        let tr_rect = Rect::from_min_size(
            card_rect.right_top() + Vec2::new(-220.0, 10.0),
            Vec2::new(210.0, 28.0),
        );
        let mut tr_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(tr_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        egui::Frame::none()
            .fill(GLASS_PILL_BG)
            .stroke(Stroke::new(1.0_f32, GLASS_PILL_BORDER))
            .rounding(Rounding::same(6.0))
            .inner_margin(Margin::symmetric(5.0, 3.0))
            .show(&mut tr_ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                if is_fullscreen {
                    if ui
                        .add(overlay_icon_btn("✕"))
                        .on_hover_text("Exit Fullscreen (Esc)")
                        .clicked()
                    {
                        self.fullscreen_cam_id = None;
                    }
                    if ui
                        .add(overlay_icon_btn("▶"))
                        .on_hover_text("Next Camera (→)")
                        .clicked()
                    {
                        self.step_fullscreen(1);
                    }
                    if ui
                        .add(overlay_icon_btn("◀"))
                        .on_hover_text("Previous Camera (←)")
                        .clicked()
                    {
                        self.step_fullscreen(-1);
                    }
                } else {
                    if ui
                        .add(overlay_icon_btn("×"))
                        .on_hover_text("Unassign Slot")
                        .clicked()
                    {
                        self.config.slot_assignments[slot_idx] = None;
                        self.save_config();
                    }
                    if ui
                        .add(overlay_icon_btn("⛶"))
                        .on_hover_text("Fullscreen")
                        .clicked()
                    {
                        self.fullscreen_cam_id = Some(cam.id.clone());
                    }
                    let swap_glyph = if self.drag_source_slot == Some(slot_idx) {
                        "⇄*"
                    } else {
                        "⇄"
                    };
                    if ui
                        .add(overlay_icon_btn(swap_glyph))
                        .on_hover_text("Swap Slot")
                        .clicked()
                    {
                        if let Some(src) = self.drag_source_slot.take() {
                            if src != slot_idx {
                                self.config.slot_assignments.swap(src, slot_idx);
                                self.save_config();
                            }
                        } else {
                            self.drag_source_slot = Some(slot_idx);
                        }
                    }
                }

                if ui
                    .add(overlay_icon_btn("⚙"))
                    .on_hover_text("Edit Camera")
                    .clicked()
                {
                    self.open_edit_camera(&cam);
                }
                if ui
                    .add(overlay_icon_btn("↻"))
                    .on_hover_text("Restart Stream / Reset Zoom")
                    .clicked()
                {
                    if let Some(zp) = self.zoom_pan.get_mut(&cam.id) {
                        zp.zoom = 1.0;
                        zp.pan = Vec2::ZERO;
                    }
                    self.streams.restart_camera(&cam, self.config.quality, ui.ctx());
                }
                if ui
                    .add(overlay_icon_btn("📷"))
                    .on_hover_text("Save PNG Snapshot")
                    .clicked()
                {
                    self.save_snapshot(&cam);
                }
            });
    }

    fn render_camera_modal(&mut self, ctx: &egui::Context) {
        if !self.camera_form.open {
            return;
        }
        let title = if self.camera_form.editing_id.is_some() {
            "Edit Camera"
        } else {
            "Add Camera"
        };

        let mut open = self.camera_form.open;
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label("Camera Name");
                ui.add(
                    egui::TextEdit::singleline(&mut self.camera_form.name)
                        .hint_text("e.g., Front Gate, NVR Ch1")
                        .desired_width(f32::INFINITY),
                );

                ui.add_space(8.0);
                ui.label("Zone / Group (optional)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.camera_form.group)
                        .hint_text("e.g., Exterior, Warehouse, Entrance")
                        .desired_width(f32::INFINITY),
                );

                ui.add_space(8.0);
                ui.checkbox(
                    &mut self.camera_form.is_mock,
                    "Use Mock Test Pattern (no RTSP camera needed)",
                );

                if !self.camera_form.is_mock {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("RTSP URL");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button(if self.camera_form.show_url {
                                    "Hide"
                                } else {
                                    "Show"
                                })
                                .clicked()
                            {
                                self.camera_form.show_url = !self.camera_form.show_url;
                            }
                        });
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.camera_form.rtsp_url)
                            .password(!self.camera_form.show_url)
                            .hint_text(
                                "rtsp://admin:password@192.168.1.100:554/Streaming/Channels/101",
                            )
                            .desired_width(f32::INFINITY),
                    );

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Templates:").size(11.5).color(TEXT_MUTED));
                        if ui.small_button("Hikvision Main").clicked() {
                            self.camera_form.rtsp_url =
                                "rtsp://admin:password@192.168.1.100:554/Streaming/Channels/101"
                                    .to_string();
                        }
                        if ui.small_button("Hikvision Sub").clicked() {
                            self.camera_form.rtsp_url =
                                "rtsp://admin:password@192.168.1.100:554/Streaming/Channels/102"
                                    .to_string();
                        }
                        if ui.small_button("Dahua").clicked() {
                            self.camera_form.rtsp_url =
                                "rtsp://admin:password@192.168.1.100:554/cam/realmonitor?channel=1&subtype=0"
                                    .to_string();
                        }
                    });

                    ui.add_space(6.0);
                    let master_label = if !self.config.master_ip.trim().is_empty() {
                        format!(
                            "Link to Master NVR IP ({})",
                            self.config.master_ip.trim()
                        )
                    } else {
                        "Link to Master NVR IP (bulk-update IP from Settings)".to_string()
                    };
                    ui.checkbox(&mut self.camera_form.use_master_ip, master_label);
                }

                if let Some(ref err) = self.camera_form.error {
                    ui.add_space(6.0);
                    ui.colored_label(STATUS_RED, err);
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Save Camera").color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE),
                            )
                            .clicked()
                        {
                            let name = self.camera_form.name.trim().to_string();
                            let url = self.camera_form.rtsp_url.trim().to_string();
                            let group = self.camera_form.group.trim().to_string();
                            if name.is_empty() {
                                self.camera_form.error = Some("Camera name is required.".into());
                                return;
                            }
                            if !self.camera_form.is_mock && url.is_empty() {
                                self.camera_form.error =
                                    Some("RTSP URL is required unless Mock is enabled.".into());
                                return;
                            }

                            if let Some(ref edit_id) = self.camera_form.editing_id {
                                if let Some(cam) =
                                    self.config.cameras.iter_mut().find(|c| &c.id == edit_id)
                                {
                                    cam.name = name;
                                    cam.rtsp_url = url;
                                    cam.group = group;
                                    cam.is_mock = self.camera_form.is_mock;
                                    cam.use_master_ip =
                                        !self.camera_form.is_mock && self.camera_form.use_master_ip;
                                }
                            } else {
                                let new_cam = CameraConfig {
                                    id: format!("cam-{}", uuid::Uuid::new_v4()),
                                    name,
                                    rtsp_url: url,
                                    group,
                                    is_mock: self.camera_form.is_mock,
                                    use_master_ip: !self.camera_form.is_mock
                                        && self.camera_form.use_master_ip,
                                };
                                self.config.cameras.push(new_cam);
                                self.config.auto_assign_slots();
                            }
                            self.save_config();
                            self.camera_form.open = false;
                        }
                        if ui.button("Cancel").clicked() {
                            self.camera_form.open = false;
                        }
                    });
                });
            });

        if !open {
            self.camera_form.open = false;
        }
    }

    fn render_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let screen = ctx.screen_rect().size();
        let max_w = (screen.x - 16.0).max(360.0);
        let max_h = (screen.y - 16.0).max(300.0);

        let default_w = self
            .config
            .settings_window_size
            .map(|s| s[0])
            .unwrap_or(540.0)
            .clamp(360.0, max_w);
        let default_h = self
            .config
            .settings_window_size
            .map(|s| s[1])
            .unwrap_or(580.0)
            .clamp(300.0, max_h);

        let default_pos = match self.config.settings_window_pos {
            Some([x, y]) => Pos2::new(
                x.clamp(8.0, (screen.x - 120.0).max(8.0)),
                y.clamp(8.0, (screen.y - 80.0).max(8.0)),
            ),
            None => Pos2::new(
                ((screen.x - default_w) * 0.5).max(8.0),
                ((screen.y - default_h) * 0.5).max(8.0),
            ),
        };

        let mut open = self.settings_open;
        let mut measured_size: Option<Vec2> = None;

        let win_resp = egui::Window::new("Settings & Config Management")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_pos(default_pos)
            .default_size(Vec2::new(default_w, default_h))
            .min_width(360.0)
            .min_height(300.0)
            .max_width(max_w)
            .max_height(max_h)
            .show(ctx, |ui| {
                let inner_size = ui.available_size();
                measured_size = Some(inner_size);
                let content_w = (inner_size.x - 6.0).max(300.0);
                let card_inner_w = (content_w - 26.0).max(260.0);
                // Grow the camera checklist smoothly as the user resizes the window taller,
                // keeping Default Base URL + Import/Export/Reset visible without scrolling.
                let cam_list_h = (inner_size.y - 310.0).max(90.0);

                egui::ScrollArea::vertical()
                    .id_salt("settings_modal_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(content_w);
                        ui.label(
                            RichText::new("RTSP URLs are encrypted on disk using Windows DPAPI.")
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(8.0);

                        // Master NVR IP Address section
                        egui::Frame::none()
                            .fill(BG_ROW)
                            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.set_width(card_inner_w);
                                ui.label(
                                    RichText::new("Master NVR IP Address")
                                        .size(13.0)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Check the NVR cameras below, enter the new IP (or IP:port / DDNS host), and click Apply to update only the checked streams.",
                                        )
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(8.0);

                                let mut trigger_apply = false;
                                ui.horizontal(|ui| {
                                    let input_w = (card_inner_w - 94.0).max(120.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.master_ip_input)
                                            .hint_text("e.g., 192.168.1.100 or nvr.ddns.net")
                                            .desired_width(input_w),
                                    );
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        trigger_apply = true;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Apply IP")
                                                    .size(12.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_BLUE)
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(84.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        trigger_apply = true;
                                    }
                                });

                                ui.add_space(8.0);

                                let non_mock_count =
                                    self.config.cameras.iter().filter(|c| !c.is_mock).count();
                                let selected_count = self
                                    .config
                                    .cameras
                                    .iter()
                                    .filter(|c| !c.is_mock && c.use_master_ip)
                                    .count();

                                let mut changed_selection = false;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(card_inner_w, 22.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "Linked Cameras ({selected_count}/{non_mock_count})"
                                            ))
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_MUTED),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button("Clear").clicked() {
                                                    for c in &mut self.config.cameras {
                                                        if !c.is_mock && c.use_master_ip {
                                                            c.use_master_ip = false;
                                                            changed_selection = true;
                                                        }
                                                    }
                                                }
                                                if ui.small_button("Select All").clicked() {
                                                    for c in &mut self.config.cameras {
                                                        if !c.is_mock && !c.use_master_ip {
                                                            c.use_master_ip = true;
                                                            changed_selection = true;
                                                        }
                                                    }
                                                }
                                                if ui
                                                    .small_button("Detect IP")
                                                    .on_hover_text(
                                                        "Fill the most common host from your cameras",
                                                    )
                                                    .clicked()
                                                {
                                                    if let Some(detected) =
                                                        self.config.detect_common_host()
                                                    {
                                                        self.master_ip_input = detected.clone();
                                                        self.master_ip_status = Some((
                                                            format!(
                                                                "Detected common host: {detected}"
                                                            ),
                                                            false,
                                                        ));
                                                    } else {
                                                        self.master_ip_status = Some((
                                                            "No RTSP camera hosts found to detect."
                                                                .into(),
                                                            true,
                                                        ));
                                                    }
                                                }
                                            },
                                        );
                                    },
                                );

                                ui.add_space(4.0);
                                if non_mock_count == 0 {
                                    ui.label(
                                        RichText::new("No RTSP cameras configured yet.")
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    egui::ScrollArea::vertical()
                                        .id_salt("master_ip_cam_list")
                                        .max_height(cam_list_h)
                                        .show(ui, |ui| {
                                            let row_w = (card_inner_w - 14.0).max(120.0);
                                            for cam in &mut self.config.cameras {
                                                if cam.is_mock {
                                                    continue;
                                                }
                                                ui.allocate_ui_with_layout(
                                                    Vec2::new(row_w, 22.0),
                                                    egui::Layout::left_to_right(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui
                                                            .checkbox(
                                                                &mut cam.use_master_ip,
                                                                &cam.name,
                                                            )
                                                            .changed()
                                                        {
                                                            changed_selection = true;
                                                        }
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                let host = extract_rtsp_host(
                                                                    &cam.rtsp_url,
                                                                )
                                                                .unwrap_or_else(|| {
                                                                    "—".to_string()
                                                                });
                                                                ui.label(
                                                                    RichText::new(host)
                                                                        .size(11.0)
                                                                        .monospace()
                                                                        .color(TEXT_MUTED),
                                                                );
                                                            },
                                                        );
                                                    },
                                                );
                                            }
                                        });
                                }

                                if changed_selection {
                                    self.save_config();
                                }

                                if trigger_apply {
                                    let has_selected = self
                                        .config
                                        .cameras
                                        .iter()
                                        .any(|c| !c.is_mock && c.use_master_ip);
                                    if !has_selected {
                                        self.master_ip_status = Some((
                                            "Check at least one camera to update its IP.".into(),
                                            true,
                                        ));
                                    } else {
                                        let target_ip = self.master_ip_input.clone();
                                        match self.config.apply_master_ip(&target_ip) {
                                            Ok(count) => {
                                                self.master_ip_input =
                                                    self.config.master_ip.clone();
                                                let msg = format!(
                                                    "Updated {count} camera(s) to {}",
                                                    self.config.master_ip
                                                );
                                                self.save_config();
                                                self.master_ip_status = Some((msg.clone(), false));
                                                self.show_toast(msg);
                                            }
                                            Err(err) => {
                                                self.master_ip_status = Some((err, true));
                                            }
                                        }
                                    }
                                }

                                if let Some((ref msg, is_err)) = self.master_ip_status {
                                    ui.add_space(6.0);
                                    ui.colored_label(
                                        if is_err { STATUS_RED } else { EMERALD },
                                        msg,
                                    );
                                }
                            });

                        ui.add_space(10.0);

                        ui.label("Default Base URL (prefilled when adding cameras)");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.config.default_base_url)
                                    .hint_text(
                                        "rtsp://admin:password@192.168.1.100:554/Streaming/Channels/",
                                    )
                                    .desired_width((content_w - 4.0).max(180.0)),
                            )
                            .changed()
                        {
                            self.save_config();
                        }

                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "Decoder: {}",
                                    self.streams.ffmpeg_display_path()
                                ))
                                .size(11.0)
                                .color(TEXT_MUTED),
                            )
                            .wrap(),
                        );

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(8.0);

                        ui.horizontal_wrapped(|ui| {
                            if ui.button("📂 Import cameras.json").clicked() {
                                let mut dlg =
                                    rfd::FileDialog::new().add_filter("JSON", &["json"]);
                                let old_dir =
                                    PathBuf::from(r"C:\Users\Administrator\Desktop\cameraview");
                                if old_dir.exists() {
                                    dlg = dlg.set_directory(old_dir);
                                }
                                if let Some(path) = dlg.pick_file() {
                                    match self.config.import_from_file(&path) {
                                        Ok(n) => {
                                            self.show_toast(format!("Imported {n} camera(s)"))
                                        }
                                        Err(e) => {
                                            self.show_toast(format!("Import failed: {e}"))
                                        }
                                    }
                                }
                            }

                            if ui.button("💾 Export (with URLs)").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_file_name("cameras.json")
                                    .add_filter("JSON", &["json"])
                                    .save_file()
                                {
                                    match self.config.export_to_file(&path, true) {
                                        Ok(()) => self.show_toast("Exported cameras.json"),
                                        Err(e) => {
                                            self.show_toast(format!("Export failed: {e}"))
                                        }
                                    }
                                }
                            }

                            if ui
                                .button(RichText::new("🗑 Reset All").color(STATUS_RED))
                                .clicked()
                            {
                                self.streams.stop_all();
                                self.textures.clear();
                                self.fullscreen_cam_id = None;
                                self.config = AppConfig::default();
                                self.master_ip_input.clear();
                                self.master_ip_status = None;
                                self.save_config();
                                self.show_toast("Configuration reset");
                            }
                        });
                    });
            });

        // Persist resized window size and dragged position after mouse release
        if ctx.input(|i| i.pointer.is_decidedly_dragging()) {
            if let Some(ref wr) = win_resp {
                if wr.response.rect.contains(
                    ctx.input(|i| i.pointer.latest_pos().unwrap_or(Pos2::new(-1.0, -1.0))),
                ) || ctx.input(|i| {
                    let p = i.pointer.press_origin().unwrap_or(Pos2::new(-1.0, -1.0));
                    wr.response.rect.expand(12.0).contains(p)
                }) {
                    self.settings_win_dirty = true;
                }
            }
        }

        if self.settings_win_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.settings_win_dirty = false;
            let mut should_save = false;

            if let Some(sz) = measured_size {
                if sz.x >= 300.0 && sz.y >= 200.0 {
                    let new_sz = [sz.x, sz.y];
                    let changed = self
                        .config
                        .settings_window_size
                        .map(|old| (old[0] - new_sz[0]).abs() > 2.0 || (old[1] - new_sz[1]).abs() > 2.0)
                        .unwrap_or(true);
                    if changed {
                        self.config.settings_window_size = Some(new_sz);
                        should_save = true;
                    }
                }
            }

            if let Some(ref wr) = win_resp {
                let pos = wr.response.rect.min;
                let new_pos = [pos.x, pos.y];
                let changed = self
                    .config
                    .settings_window_pos
                    .map(|old| (old[0] - new_pos[0]).abs() > 2.0 || (old[1] - new_pos[1]).abs() > 2.0)
                    .unwrap_or(true);
                if changed {
                    self.config.settings_window_pos = Some(new_pos);
                    should_save = true;
                }
            }

            if should_save {
                self.save_config();
            }
        }

        self.settings_open = open;
    }
}

impl eframe::App for NovaCamApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.metrics.update_if_due();
        self.handle_frameless_resize(ctx);
        self.handle_keyboard(ctx);
        self.sync_streams(ctx);
        self.render_top_navbar(ctx);
        self.render_sidebar(ctx);
        self.render_grid(ctx);
        self.render_camera_modal(ctx);
        self.render_settings_modal(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.streams.stop_all();
    }
}

#[derive(Clone, Copy)]
enum WindowControlKind {
    Minimize,
    Maximize { is_maximized: bool },
    Close,
}

fn draw_window_control_btn(ui: &mut egui::Ui, kind: WindowControlKind) -> egui::Response {
    let size = Vec2::new(34.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();

    let bg = match kind {
        WindowControlKind::Close if pressed => Color32::from_rgb(178, 40, 28),
        WindowControlKind::Close if hovered => Color32::from_rgb(196, 43, 28),
        _ if pressed => Color32::from_rgb(48, 52, 62),
        _ if hovered => Color32::from_rgb(34, 37, 45),
        _ => Color32::TRANSPARENT,
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, Rounding::same(5.0), bg);
    }

    let fg = if matches!(kind, WindowControlKind::Close) && (hovered || pressed) {
        Color32::WHITE
    } else if hovered {
        TEXT_PRIMARY
    } else {
        TEXT_MUTED
    };

    let c = rect.center();
    let stroke = Stroke::new(1.25_f32, fg);
    let p = ui.painter();

    match kind {
        WindowControlKind::Minimize => {
            p.line_segment([Pos2::new(c.x - 5.0, c.y + 0.5), Pos2::new(c.x + 5.0, c.y + 0.5)], stroke);
        }
        WindowControlKind::Maximize { is_maximized } => {
            if is_maximized {
                // Overlapping Windows restore squares
                let front = Rect::from_min_size(Pos2::new(c.x - 4.5, c.y - 2.5), Vec2::splat(7.0));
                let back_tl = Pos2::new(c.x - 2.5, c.y - 4.5);
                let back_tr = Pos2::new(c.x + 4.5, c.y - 4.5);
                let back_br = Pos2::new(c.x + 4.5, c.y + 2.5);
                p.line_segment([back_tl, back_tr], stroke);
                p.line_segment([back_tr, back_br], stroke);
                p.rect_stroke(front, Rounding::same(1.0), stroke);
            } else {
                let box_rect = Rect::from_center_size(c, Vec2::splat(9.0));
                p.rect_stroke(box_rect, Rounding::same(1.0), stroke);
            }
        }
        WindowControlKind::Close => {
            let r = 4.2_f32;
            p.line_segment([Pos2::new(c.x - r, c.y - r), Pos2::new(c.x + r, c.y + r)], stroke);
            p.line_segment([Pos2::new(c.x + r, c.y - r), Pos2::new(c.x - r, c.y + r)], stroke);
        }
    }

    resp
}

fn segmented_pill(label: &str, active: bool, height: f32) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(label)
            .size(11.5)
            .strong()
            .color(if active { Color32::WHITE } else { TEXT_MUTED }),
    )
    .fill(if active { ACCENT_BLUE } else { Color32::TRANSPARENT })
    .stroke(Stroke::NONE)
    .rounding(Rounding::same(5.0))
    .min_size(Vec2::new(0.0, height))
}

fn header_icon_btn(glyph: &str, active: bool) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(glyph)
            .size(13.0)
            .color(if active { Color32::WHITE } else { TEXT_MUTED }),
    )
    .fill(if active { ACCENT_BLUE } else { BG_ROW })
    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
    .rounding(Rounding::same(6.0))
    .min_size(Vec2::new(28.0, 26.0))
}

fn overlay_icon_btn(glyph: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(glyph).size(12.0).color(TEXT_PRIMARY))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(4.0))
        .min_size(Vec2::new(22.0, 20.0))
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CHROME;
    visuals.window_fill = BG_SURFACE;
    visuals.extreme_bg_color = BG_ROW;
    visuals.widgets.noninteractive.bg_fill = BG_ROW;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    visuals.widgets.inactive.bg_fill = BG_ROW;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(32, 35, 43);
    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.selection.bg_fill = ACCENT_BLUE;
    ctx.set_visuals(visuals);
}
