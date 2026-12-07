//! File formats and the codec interface (spec 02 §8).

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileFormat {
    Jpeg,
    Png,
    Tiff,
    Bmp,
    Webp,
    Heif,
    Raw,
    Other,
}

impl FileFormat {
    /// Format implied by a file extension (case-insensitive).
    pub fn from_path(path: &Path) -> FileFormat {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => FileFormat::Jpeg,
            "png" => FileFormat::Png,
            "tif" | "tiff" => FileFormat::Tiff,
            "bmp" | "dib" => FileFormat::Bmp,
            "webp" => FileFormat::Webp,
            "heic" | "heif" | "hif" => FileFormat::Heif,
            "arw" | "dng" | "cr2" | "cr3" | "nef" | "nrw" | "raf" | "orf" | "rw2" | "pef" | "srw" | "sr2" => {
                FileFormat::Raw
            }
            _ => FileFormat::Other,
        }
    }

    /// Formats `export` can write, by the name used in commands.
    pub fn from_export_name(name: &str) -> Option<FileFormat> {
        match name {
            "jpeg" => Some(FileFormat::Jpeg),
            "png" => Some(FileFormat::Png),
            "tiff" => Some(FileFormat::Tiff),
            _ => None,
        }
    }

    pub fn export_name(self) -> &'static str {
        match self {
            FileFormat::Jpeg => "jpeg",
            FileFormat::Png => "png",
            FileFormat::Tiff => "tiff",
            FileFormat::Bmp => "bmp",
            FileFormat::Webp => "webp",
            FileFormat::Heif => "heif",
            FileFormat::Raw => "raw",
            FileFormat::Other => "other",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            FileFormat::Jpeg => "jpg",
            FileFormat::Png => "png",
            FileFormat::Tiff => "tif",
            _ => "bin",
        }
    }

    pub fn is_exportable(self) -> bool {
        matches!(self, FileFormat::Jpeg | FileFormat::Png | FileFormat::Tiff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(FileFormat::from_path(Path::new("a/B.JPG")), FileFormat::Jpeg);
        assert_eq!(FileFormat::from_path(Path::new("x.arw")), FileFormat::Raw);
        assert_eq!(FileFormat::from_path(Path::new("x")), FileFormat::Other);
    }
}
