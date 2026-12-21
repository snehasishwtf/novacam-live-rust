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
    #[serde(default)]
    pub use_master_ip: bool,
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
    pub master_ip: String,
    #[serde(default)]
    pub settings_window_size: Option<[f32; 2]>,
    #[serde(default)]
    pub settings_window_pos: Option<[f32; 2]>,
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
            master_ip: String::new(),
            settings_window_size: None,
            settings_window_pos: None,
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

    /// Update `master_ip` and rewrite the host (and optional port if supplied)
    /// for every non-mock camera with `use_master_ip == true`.
    /// Returns the number of cameras whose RTSP URL was updated.
    pub fn apply_master_ip(&mut self, raw_ip: &str) -> Result<usize, String> {
        let (clean_host, clean_port) = parse_host_and_optional_port(raw_ip)?;

        // Also validate the normalized string we store as master_ip
        self.master_ip = match clean_port {
            Some(port) => format!("{clean_host}:{port}"),
            None => clean_host.clone(),
        };

        let mut updated = 0usize;
        for cam in &mut self.cameras {
            if cam.is_mock || !cam.use_master_ip || cam.rtsp_url.trim().is_empty() {
                continue;
            }
            if let Ok(new_url) = replace_rtsp_host_parts(&cam.rtsp_url, &clean_host, clean_port) {
                if new_url != cam.rtsp_url {
                    cam.rtsp_url = new_url;
                }
                updated += 1;
            }
        }
        Ok(updated)
    }

    /// Returns the most common host (IP/domain) among non-mock cameras, if any.
    pub fn detect_common_host(&self) -> Option<String> {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for cam in &self.cameras {
            if cam.is_mock {
                continue;
            }
            if let Some(host) = extract_rtsp_host(&cam.rtsp_url) {
                *counts.entry(host).or_insert(0) += 1;
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
            .map(|(h, _)| h)
    }
}

/// Extract host string (without port/credentials) from an RTSP URL.
pub fn extract_rtsp_host(rtsp_url: &str) -> Option<String> {
    let parsed = url::Url::parse(rtsp_url.trim()).ok()?;
    parsed.host_str().map(|h| h.to_string())
}

fn parse_host_and_optional_port(raw: &str) -> Result<(String, Option<u16>), String> {
    let mut s = raw.trim();
    if let Some(rest) = s
        .strip_prefix("rtsp://")
        .or_else(|| s.strip_prefix("rtsps://"))
        .or_else(|| s.strip_prefix("http://"))
        .or_else(|| s.strip_prefix("https://"))
    {
        s = rest;
    }
    if let Some((before_slash, _)) = s.split_once('/') {
        s = before_slash;
    }
    if let Some((_, after_at)) = s.rsplit_once('@') {
        s = after_at;
    }
    let s = s.trim();
    if s.is_empty() {
        return Err("Master IP / host cannot be empty.".into());
    }

    let (host, port) = if s.starts_with('[') {
        let end = s
            .find(']')
            .ok_or_else(|| "Invalid IPv6 address format.".to_string())?;
        let host = s[..=end].to_string();
        let rest = &s[end + 1..];
        let port = if rest.is_empty() {
            None
        } else if let Some(p_str) = rest.strip_prefix(':') {
            Some(
                p_str
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid port: '{p_str}'"))?,
            )
        } else {
            return Err(format!("Invalid host format: '{s}'"));
        };
        (host, port)
    } else if s.matches(':').count() == 1 {
        let (h, p_str) = s.split_once(':').unwrap();
        let h = h.trim();
        if h.is_empty() {
            return Err("Master IP / host cannot be empty.".into());
        }
        let port = p_str
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("Invalid port: '{p_str}'"))?;
        (h.to_string(), Some(port))
    } else if s.matches(':').count() > 1 {
        // Bare IPv6 literal
        (format!("[{s}]"), None)
    } else {
        (s.to_string(), None)
    };

    // Validate host with `url` crate so bad characters are caught upfront.
    let mut probe = url::Url::parse("rtsp://127.0.0.1:554/").map_err(|e| e.to_string())?;
    probe
        .set_host(Some(&host))
        .map_err(|_| format!("Invalid IP address or hostname: '{host}'"))?;

    Ok((host, port))
}

fn replace_rtsp_host_parts(
    rtsp_url: &str,
    new_host: &str,
    new_port: Option<u16>,
) -> Result<String, String> {
    let mut parsed = url::Url::parse(rtsp_url.trim()).map_err(|e| e.to_string())?;
    parsed
        .set_host(Some(new_host))
        .map_err(|_| format!("Invalid host: '{new_host}'"))?;
    if let Some(port) = new_port {
        parsed
            .set_port(Some(port))
            .map_err(|_| format!("Invalid port: '{port}'"))?;
    }
    Ok(parsed.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_master_ip_updates_only_checked_non_mock_cameras() {
        let mut cfg = AppConfig {
            cameras: vec![
                CameraConfig {
                    id: "1".into(),
                    name: "NVR Ch1".into(),
                    rtsp_url: "rtsp://admin:pass%401@192.168.1.10:554/Streaming/Channels/101"
                        .into(),
                    is_mock: false,
                    group: String::new(),
                    use_master_ip: true,
                },
                CameraConfig {
                    id: "2".into(),
                    name: "NVR Ch2".into(),
                    rtsp_url: "rtsp://admin:pass%401@192.168.1.10:554/cam/realmonitor?channel=2&subtype=0".into(),
                    is_mock: false,
                    group: String::new(),
                    use_master_ip: true,
                },
                CameraConfig {
                    id: "3".into(),
                    name: "Tapo Standalone".into(),
                    rtsp_url: "rtsp://user:pw@192.168.1.77:554/stream1".into(),
                    is_mock: false,
                    group: String::new(),
                    use_master_ip: false,
                },
                CameraConfig {
                    id: "4".into(),
                    name: "Mock".into(),
                    rtsp_url: String::new(),
                    is_mock: true,
                    group: String::new(),
                    use_master_ip: true,
                },
            ],
            ..Default::default()
        };

        let updated = cfg.apply_master_ip("192.168.1.250").unwrap();
        assert_eq!(updated, 2);
        assert_eq!(cfg.master_ip, "192.168.1.250");
        assert_eq!(
            cfg.cameras[0].rtsp_url,
            "rtsp://admin:pass%401@192.168.1.250:554/Streaming/Channels/101"
        );
        assert_eq!(
            cfg.cameras[1].rtsp_url,
            "rtsp://admin:pass%401@192.168.1.250:554/cam/realmonitor?channel=2&subtype=0"
        );
        // Unchecked camera remains untouched
        assert_eq!(
            cfg.cameras[2].rtsp_url,
            "rtsp://user:pw@192.168.1.77:554/stream1"
        );
    }

    #[test]
    fn apply_master_ip_handles_prefix_and_optional_port() {
        let mut cfg = AppConfig {
            cameras: vec![CameraConfig {
                id: "1".into(),
                name: "NVR Ch1".into(),
                rtsp_url: "rtsp://admin:pw@192.168.1.10:554/Streaming/Channels/101".into(),
                is_mock: false,
                group: String::new(),
                use_master_ip: true,
            }],
            ..Default::default()
        };

        let updated = cfg.apply_master_ip("rtsp://nvr.ddns.net:8554/ignored").unwrap();
        assert_eq!(updated, 1);
        assert_eq!(cfg.master_ip, "nvr.ddns.net:8554");
        assert_eq!(
            cfg.cameras[0].rtsp_url,
            "rtsp://admin:pw@nvr.ddns.net:8554/Streaming/Channels/101"
        );
    }

    #[test]
    fn apply_master_ip_rejects_empty_or_bad_input() {
        let mut cfg = AppConfig::default();
        assert!(cfg.apply_master_ip("   ").is_err());
        assert!(cfg.apply_master_ip("192.168.1.10:notaport").is_err());
    }

    #[test]
    fn detect_common_host_picks_majority_nvr_host() {
        let cfg = AppConfig {
            cameras: vec![
                CameraConfig {
                    id: "1".into(),
                    name: "1".into(),
                    rtsp_url: "rtsp://a:b@192.168.0.50:554/1".into(),
                    is_mock: false,
                    group: String::new(),
                    use_master_ip: false,
                },
                CameraConfig {
                    id: "2".into(),
                    name: "2".into(),
                    rtsp_url: "rtsp://a:b@192.168.0.50:554/2".into(),
                    is_mock: false,
                    group: String::new(),
                    use_master_ip: false,
                },
                CameraConfig {
                    id: "3".into(),
                    name: "Tapo".into(),
                    rtsp_url: "rtsp://a:b@192.168.0.99:554/stream1".into(),
                    is_mock: false,
                    group: String::new(),
                    use_master_ip: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(cfg.detect_common_host().as_deref(), Some("192.168.0.50"));
    }
}
