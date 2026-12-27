//! Text in an image, read by the OCR engine that ships with Windows 10 and 11
//! (Windows.Media.Ocr). It uses the languages installed for the user; nothing is downloaded.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrError {
    /// The file is missing or not an image Windows can open.
    Unreadable(String),
    /// No OCR language is installed for this Windows user.
    NoEngine,
    /// Not Windows.
    Unsupported,
    Failed(String),
}

impl std::fmt::Display for OcrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OcrError::Unreadable(p) => write!(f, "{p} could not be opened as an image."),
            OcrError::NoEngine => f.write_str("Windows has no text-recognition language installed (Settings > Time & language > Language)."),
            OcrError::Unsupported => f.write_str("Reading text from images needs Windows 10 or 11."),
            OcrError::Failed(e) => write!(f, "Text recognition failed: {e}"),
        }
    }
}

/// Reads the text in the image at `path`, one line per text line.
#[cfg(windows)]
pub fn read_text(path: &Path) -> Result<String, OcrError> {
    imp::read_text(path)
}

#[cfg(not(windows))]
pub fn read_text(_path: &Path) -> Result<String, OcrError> {
    Err(OcrError::Unsupported)
}

#[cfg(windows)]
mod imp {
    use super::OcrError;
    use std::path::Path;
    use windows::core::HSTRING;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform, ColorManagementMode, ExifOrientationMode, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::{FileAccessMode, StorageFile};

    fn failed(e: windows::core::Error) -> OcrError {
        OcrError::Failed(e.message().to_string())
    }

    pub fn read_text(path: &Path) -> Result<String, OcrError> {
        let shown = path.display().to_string();
        let abs = std::path::absolute(path).map_err(|_| OcrError::Unreadable(shown.clone()))?;
        if !abs.is_file() {
            return Err(OcrError::Unreadable(shown));
        }
        let unreadable = |_| OcrError::Unreadable(shown.clone());
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(abs.as_os_str())).and_then(|op| op.join()).map_err(unreadable)?;
        let stream = file.OpenAsync(FileAccessMode::Read).and_then(|op| op.join()).map_err(unreadable)?;
        let decoder = BitmapDecoder::CreateAsync(&stream).and_then(|op| op.join()).map_err(unreadable)?;

        // The engine refuses images larger than its limit (about 2,600 pixels a side): scale down.
        let max = OcrEngine::MaxImageDimension().map_err(failed)?;
        let (w, h) = (decoder.OrientedPixelWidth().map_err(failed)?, decoder.OrientedPixelHeight().map_err(failed)?);
        let scale = (max as f64 / w.max(h) as f64).min(1.0);
        let transform = BitmapTransform::new().map_err(failed)?;
        transform.SetScaledWidth(((w as f64 * scale) as u32).max(1)).map_err(failed)?;
        transform.SetScaledHeight(((h as f64 * scale) as u32).max(1)).map_err(failed)?;
        transform.SetInterpolationMode(BitmapInterpolationMode::Fant).map_err(failed)?;
        let bitmap: SoftwareBitmap = decoder
            .GetSoftwareBitmapTransformedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Premultiplied, &transform, ExifOrientationMode::RespectExifOrientation, ColorManagementMode::DoNotColorManage)
            .and_then(|op| op.join())
            .map_err(failed)?;

        let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| OcrError::NoEngine)?;
        let result = engine.RecognizeAsync(&bitmap).and_then(|op| op.join()).map_err(failed)?;
        let lines = result.Lines().map_err(failed)?;
        let mut out = Vec::new();
        for line in lines {
            out.push(line.Text().map_err(failed)?.to_string());
        }
        Ok(out.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_says_so() {
        let e = read_text(Path::new("no-such-image-here.png")).unwrap_err();
        assert_eq!(e.to_string(), "no-such-image-here.png could not be opened as an image.");
    }

    /// A drawn packaging label (made for this test, not from a real product).
    #[cfg(windows)]
    #[test]
    fn reads_the_words_on_packaging() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/packaging.png");
        let text = read_text(&p).unwrap().to_lowercase();
        assert!(text.contains("portable blender"), "{text}");
        assert!(text.contains("380ml") || text.contains("380 ml"), "{text}");
    }

    #[test]
    fn a_text_file_is_not_an_image() {
        let e = read_text(Path::new(env!("CARGO_MANIFEST_PATH"))).unwrap_err();
        assert!(matches!(e, OcrError::Unreadable(_)), "{e:?}");
    }
}
