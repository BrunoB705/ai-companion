use std::fs;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024; // 5 MB
pub const MAX_VRM_BYTES: usize = 30 * 1024 * 1024; // 30 MB
pub const MIN_AVATAR_SIZE_PX: u32 = 120;
pub const MAX_AVATAR_SIZE_PX: u32 = 720;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarAssetSlot {
    Idle,
    Talking,
    Blink,
    Thinking,
    Vrm,
}

impl AvatarAssetSlot {
    pub fn parse(raw: &str) -> Result<Self, AvatarError> {
        match raw.trim() {
            "idle" => Ok(Self::Idle),
            "talking" => Ok(Self::Talking),
            "blink" => Ok(Self::Blink),
            "thinking" => Ok(Self::Thinking),
            "vrm" => Ok(Self::Vrm),
            other => Err(AvatarError::InvalidSlot(other.to_string())),
        }
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Talking => "talking",
            Self::Blink => "blink",
            Self::Thinking => "thinking",
            Self::Vrm => "vrm",
        }
    }

    pub fn is_vrm(self) -> bool {
        matches!(self, Self::Vrm)
    }
}

#[derive(Debug, Error)]
pub enum AvatarError {
    #[error("ranura de avatar inválida: {0}")]
    InvalidSlot(String),
    #[error("nombre de archivo de avatar inválido")]
    InvalidFileName,
    #[error("el archivo supera el tamaño máximo permitido")]
    FileTooLarge,
    #[error("formato de archivo no soportado o corrupto")]
    UnsupportedFormat,
    #[error("archivo de avatar no encontrado")]
    NotFound,
    #[error("error de E/S al acceder a los archivos de avatar: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct AvatarAssetStore {
    dir: PathBuf,
}

impl AvatarAssetStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn default_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("ai-companion").join("avatars")
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn save_asset(
        &self,
        slot: AvatarAssetSlot,
        bytes: &[u8],
    ) -> Result<String, AvatarError> {
        let max_bytes = if slot.is_vrm() {
            MAX_VRM_BYTES
        } else {
            MAX_IMAGE_BYTES
        };
        if bytes.is_empty() {
            return Err(AvatarError::UnsupportedFormat);
        }
        if bytes.len() > max_bytes {
            return Err(AvatarError::FileTooLarge);
        }

        let ext = if slot.is_vrm() {
            if !is_valid_glb_vrm(bytes) {
                return Err(AvatarError::UnsupportedFormat);
            }
            "vrm"
        } else {
            detect_image_extension(bytes).ok_or(AvatarError::UnsupportedFormat)?
        };

        fs::create_dir_all(&self.dir)?;

        // Clean up any previous file for the same slot with a different extension.
        self.remove_slot_files(slot);

        let file_name = format!("{}.{ext}", slot.prefix());
        let target = self.dir.join(&file_name);
        fs::write(&target, bytes)?;
        Ok(file_name)
    }

    pub fn read_asset(&self, file_name: &str) -> Result<Vec<u8>, AvatarError> {
        if !is_safe_asset_name(file_name) {
            return Err(AvatarError::InvalidFileName);
        }
        let path = self.dir.join(file_name);
        if !path.is_file() {
            return Err(AvatarError::NotFound);
        }
        Ok(fs::read(path)?)
    }

    pub fn delete_slot(&self, slot: AvatarAssetSlot) {
        self.remove_slot_files(slot);
    }

    fn remove_slot_files(&self, slot: AvatarAssetSlot) {
        let prefix = slot.prefix();
        for ext in ["jpg", "jpeg", "png", "webp", "vrm"] {
            let candidate = self.dir.join(format!("{prefix}.{ext}"));
            if candidate.is_file() {
                let _ = fs::remove_file(candidate);
            }
        }
    }
}

pub fn clamp_avatar_size(size_px: u32) -> u32 {
    size_px.clamp(MIN_AVATAR_SIZE_PX, MAX_AVATAR_SIZE_PX)
}

pub fn is_safe_asset_name(name: &str) -> bool {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
        || name.contains("..")
    {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

pub fn detect_image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    if bytes.len() >= 8
        && bytes[0..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
    {
        return Some("png");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    None
}

/// VRM 0.x y 1.0 usan contenedor binario glTF 2.0 (magic `glTF` = `0x46546C67` en los primeros 4 bytes).
pub fn is_valid_glb_vrm(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"glTF"
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn saves_reads_and_replaces_image_assets_safely() {
        let dir = tempdir().unwrap();
        let store = AvatarAssetStore::new(dir.path().to_path_buf());

        let jpg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let saved_jpg = store.save_asset(AvatarAssetSlot::Idle, &jpg_bytes).unwrap();
        assert_eq!(saved_jpg, "idle.jpg");
        assert_eq!(store.read_asset(&saved_jpg).unwrap(), jpg_bytes);

        // Replacing idle with PNG removes old idle.jpg.
        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        let saved_png = store.save_asset(AvatarAssetSlot::Idle, &png_bytes).unwrap();
        assert_eq!(saved_png, "idle.png");
        assert!(!dir.path().join("idle.jpg").exists());
        assert_eq!(store.read_asset(&saved_png).unwrap(), png_bytes);

        store.delete_slot(AvatarAssetSlot::Idle);
        assert!(matches!(
            store.read_asset(&saved_png),
            Err(AvatarError::NotFound)
        ));
    }

    #[test]
    fn validates_vrm_and_rejects_bad_formats_and_traversal() {
        let dir = tempdir().unwrap();
        let store = AvatarAssetStore::new(dir.path().to_path_buf());

        let glb_bytes = b"glTF\x02\x00\x00\x00\x20\x00\x00\x00";
        let saved_vrm = store.save_asset(AvatarAssetSlot::Vrm, glb_bytes).unwrap();
        assert_eq!(saved_vrm, "vrm.vrm");

        assert!(matches!(
            store.save_asset(AvatarAssetSlot::Vrm, b"not-a-vrm-file"),
            Err(AvatarError::UnsupportedFormat)
        ));
        assert!(matches!(
            store.save_asset(AvatarAssetSlot::Talking, b"plain text"),
            Err(AvatarError::UnsupportedFormat)
        ));
        assert!(matches!(
            store.read_asset("../settings.json"),
            Err(AvatarError::InvalidFileName)
        ));
    }
}
