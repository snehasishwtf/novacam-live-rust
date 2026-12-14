use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const ENC_PREFIX: &str = "enc:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GridLayout {
    #[serde(rename = "1x1")]
    OneByOne,
    #[serde(rename = "2x2")]
    TwoByTwo,
    #[serde(rename = "3x3")]
    ThreeByThree,
    #[serde(rename = "1+5")]
    Spotlight,
}

impl Default for GridLayout {
    fn default() -> Self {
        Self::TwoByTwo
    }
}

impl GridLayout {
    pub fn slots(self) -> usize {
        match self {
            Self::OneByOne => 1,
            Self::TwoByTwo => 4,
            Self::ThreeByThree => 9,
            Self::Spotlight => 6,
        }
    }

    pub fn cols(self) -> usize {
        match self {
            Self::OneByOne => 1,
            Self::TwoByTwo => 2,
            Self::ThreeByThree => 3,
            Self::Spotlight => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OneByOne => "1x1",
            Self::TwoByTwo => "2x2",
            Self::ThreeByThree => "3x3",
            Self::Spotlight => "1+5",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamQuality {
    Low,      // SD 640x360
    Balanced, // Auto
    Hd,       // HD 1280x720
}

impl Default for StreamQuality {
    fn default() -> Self {
        Self::Balanced
    }
}

impl StreamQuality {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Low => (640, 360),
            Self::Balanced => (960, 540),
            Self::Hd => (1280, 720),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub rtsp_url: String,
    #[serde(default)]
    pub is_mock: bool,
    #[serde(default)]
    pub group: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub cameras: Vec<CameraConfig>,
    #[serde(default)]
    pub layout: GridLayout,
    #[serde(default)]
    pub quality: StreamQuality,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default)]
    pub slot_assignments: Vec<Option<String>>,
    #[serde(default)]
    pub default_base_url: String,
    #[serde(default)]
    pub ffmpeg_path: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            cameras: Vec::new(),
            layout: GridLayout::TwoByTwo,
            quality: StreamQuality::Balanced,
            sidebar_collapsed: false,
            slot_assignments: vec![None; 9],
            default_base_url: String::new(),
            ffmpeg_path: String::new(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(proj) = ProjectDirs::from("com", "novacam", "NovaCamLive") {
        let dir = proj.config_dir().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

pub fn config_file_path() -> PathBuf {
    config_dir().join("config.json")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_file_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                for cam in &mut cfg.cameras {
                    cam.rtsp_url = decrypt_rtsp_url(&cam.rtsp_url);
                }
                cfg.normalize_slots();
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let mut to_save = self.clone();
        for cam in &mut to_save.cameras {
            cam.rtsp_url = encrypt_rtsp_url(&cam.rtsp_url);
        }
        let json = serde_json::to_string_pretty(&to_save).map_err(|e| e.to_string())?;
        let path = config_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&path, json).map_err(|e| e.to_string())
    }

    pub fn normalize_slots(&mut self) {
        if self.slot_assignments.len() < 9 {
            self.slot_assignments.resize(9, None);
        }
        // Clear any slot pointing to a deleted camera
        for slot in &mut self.slot_assignments {
            if let Some(id) = slot {
                if !self.cameras.iter().any(|c| &c.id == id) {
                    *slot = None;
                }
            }
        }
    }

    pub fn auto_assign_slots(&mut self) {
        self.normalize_slots();
        for cam in &self.cameras {
            if !self
                .slot_assignments
                .iter()
                .any(|s| s.as_deref() == Some(cam.id.as_str()))
            {
                if let Some(empty) = self.slot_assignments.iter_mut().find(|s| s.is_none()) {
                    *empty = Some(cam.id.clone());
                }
            }
        }
    }

    /// Import cameras from either a full AppConfig JSON or a plain `cameras.json` array.
    pub fn import_from_file(&mut self, path: &Path) -> Result<usize, String> {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut imported: Vec<CameraConfig> =
            if let Ok(list) = serde_json::from_str::<Vec<CameraConfig>>(&raw) {
                list
            } else if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
                cfg.cameras
            } else {
                return Err("Invalid JSON format: expected camera array or NovaCam config".into());
            };

        let mut count = 0;
        for mut cam in imported.drain(..) {
            cam.rtsp_url = decrypt_rtsp_url(&cam.rtsp_url);
            if cam.id.trim().is_empty() {
                cam.id = format!("cam-{}", uuid::Uuid::new_v4());
            }
            if let Some(existing) = self.cameras.iter_mut().find(|c| c.id == cam.id) {
                *existing = cam;
            } else {
                self.cameras.push(cam);
            }
            count += 1;
        }
        self.auto_assign_slots();
        self.save()?;
        Ok(count)
    }

    pub fn export_to_file(&self, path: &Path, include_urls: bool) -> Result<(), String> {
        let mut cams = self.cameras.clone();
        if !include_urls {
            for c in &mut cams {
                c.rtsp_url.clear();
            }
        }
        let json = serde_json::to_string_pretty(&cams).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())
    }
}

/// Encrypt an RTSP URL using Windows DPAPI (`CryptProtectData`) so credentials
/// are not stored in plaintext on disk.
#[cfg(windows)]
pub fn encrypt_rtsp_url(value: &str) -> String {
    if value.is_empty() || value.starts_with(ENC_PREFIX) {
        return value.to_string();
    }
    unsafe {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        let bytes = value.as_bytes();
        let mut in_blob = CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };

        let ok = CryptProtectData(
            &mut in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );

        if ok != 0 && !out_blob.pbData.is_null() {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let encoded = format!("{ENC_PREFIX}{}", BASE64.encode(slice));
            LocalFree(out_blob.pbData as _);
            encoded
        } else {
            value.to_string()
        }
    }
}

/// Decrypt an `enc:<base64>` RTSP URL using Windows DPAPI (`CryptUnprotectData`).
#[cfg(windows)]
pub fn decrypt_rtsp_url(value: &str) -> String {
    if !value.starts_with(ENC_PREFIX) {
        return value.to_string();
    }
    let b64 = &value[ENC_PREFIX.len()..];
    let Ok(cipher) = BASE64.decode(b64) else {
        return String::new();
    };
    unsafe {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        let mut in_blob = CRYPT_INTEGER_BLOB {
            cbData: cipher.len() as u32,
            pbData: cipher.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };

        let ok = CryptUnprotectData(
            &mut in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );

        if ok != 0 && !out_blob.pbData.is_null() {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let plain = String::from_utf8_lossy(slice).to_string();
            LocalFree(out_blob.pbData as _);
            plain
        } else {
            // Could be an Electron safeStorage blob or a different user's DPAPI key.
            String::new()
        }
    }
}

#[cfg(not(windows))]
pub fn encrypt_rtsp_url(value: &str) -> String {
    value.to_string()
}

#[cfg(not(windows))]
pub fn decrypt_rtsp_url(value: &str) -> String {
    if value.starts_with(ENC_PREFIX) {
        String::new()
    } else {
        value.to_string()
    }
}
