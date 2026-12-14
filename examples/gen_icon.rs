use image::imageops::FilterType;
use image::ImageEncoder;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let src_path = Path::new("assets/icon.png");
    let out_path = Path::new("assets/novacam.ico");

    println!("Loading {}...", src_path.display());
    let img = image::open(src_path)?.to_rgba8();
    let sizes: [u32; 6] = [16, 24, 32, 48, 64, 256];

    let mut png_layers: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());
    for &size in &sizes {
        let resized = image::imageops::resize(&img, size, size, FilterType::Lanczos3);
        let mut png_bytes = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
        encoder.write_image(
            resized.as_raw(),
            size,
            size,
            image::ExtendedColorType::Rgba8,
        )?;
        println!("  Encoded {}x{} PNG layer ({} bytes)", size, size, png_bytes.len());
        png_layers.push((size, png_bytes));
    }

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = File::create(out_path)?;

    // ICONDIR header (6 bytes)
    file.write_all(&0u16.to_le_bytes())?; // reserved
    file.write_all(&1u16.to_le_bytes())?; // type = 1 (ICO)
    file.write_all(&(png_layers.len() as u16).to_le_bytes())?;

    // ICONDIRENTRY table (16 bytes per entry)
    let mut offset = 6u32 + (16u32 * png_layers.len() as u32);
    for (size, png_bytes) in &png_layers {
        let dim_byte: u8 = if *size >= 256 { 0 } else { *size as u8 };
        file.write_all(&[dim_byte, dim_byte, 0, 0])?; // width, height, colorCount, reserved
        file.write_all(&1u16.to_le_bytes())?; // planes
        file.write_all(&32u16.to_le_bytes())?; // bit count
        file.write_all(&(png_bytes.len() as u32).to_le_bytes())?; // bytes in res
        file.write_all(&offset.to_le_bytes())?; // image offset
        offset += png_bytes.len() as u32;
    }

    // Image payloads
    for (_, png_bytes) in &png_layers {
        file.write_all(png_bytes)?;
    }

    println!("Wrote multi-resolution icon to {}", out_path.display());
    Ok(())
}
