#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod stream;

use app::NovaCamApp;
use eframe::egui;
use image::imageops::FilterType;
use std::sync::Arc;

pub fn load_icon_rgba(target_size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?;
    let rgba_img = if img.width() != target_size || img.height() != target_size {
        img.resize_exact(target_size, target_size, FilterType::Lanczos3)
            .to_rgba8()
    } else {
        img.to_rgba8()
    };
    let (width, height) = rgba_img.dimensions();
    Some((rgba_img.into_raw(), width, height))
}

fn load_window_icon() -> Option<egui::IconData> {
    let (rgba, width, height) = load_icon_rgba(256)?;
    Some(egui::IconData {
        rgba,
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("NovaCam Live")
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size([1360.0, 840.0])
        .with_min_inner_size([1024.0, 640.0]);

    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "NovaCam Live",
        options,
        Box::new(|cc| Ok(Box::new(NovaCamApp::new(cc)))),
    )
}
