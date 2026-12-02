use crate::models::WindowRect;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretKind {
    ApiKey,
    CurrencyBalance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretMatch {
    pub kind: SecretKind,
    pub snippet: String,
    pub rect: WindowRect,
}

struct SecretPatterns {
    api_key: Regex,
    currency: Regex,
}

fn patterns() -> &'static SecretPatterns {
    static PATTERNS: OnceLock<SecretPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| SecretPatterns {
        api_key: Regex::new(
            r"(?i)\b(sk-(?:live-|proj-)?[a-z0-9_-]{12,}|ghp_[a-z0-9]{20,}|github_pat_[a-z0-9_]{20,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16}|eyJ[a-zA-Z0-9_-]{10,}\.[a-zA-Z0-9_-]{10,})\b",
        )
        .expect("valid api_key regex"),
        currency: Regex::new(
            r"(?i)(?:Rp\.?\s?\d{1,3}(?:[.,]\d{3})+(?:[.,]\d{2})?|\$\s?\d{1,3}(?:,\d{3})+(?:\.\d{2})?)",
        )
        .expect("valid currency regex"),
    })
}

/// Pure-Rust classifier for OCR word/line text.
pub fn classify_text_secret(
    text: &str,
    detect_api_keys: bool,
    detect_balances: bool,
) -> Option<SecretKind> {
    let p = patterns();
    if detect_api_keys && p.api_key.is_match(text) {
        return Some(SecretKind::ApiKey);
    }
    if detect_balances && p.currency.is_match(text) {
        return Some(SecretKind::CurrencyBalance);
    }
    None
}

/// Runs local offline OCR using Windows native `Windows.Media.Ocr` API when available
/// and returns bounding rectangles of matched secrets.
#[cfg(windows)]
pub fn scan_rgba_for_secrets(
    rgba: &[u8],
    width: u32,
    height: u32,
    detect_api_keys: bool,
    detect_balances: bool,
) -> Vec<SecretMatch> {
    if (!detect_api_keys && !detect_balances) || width == 0 || height == 0 {
        return Vec::new();
    }

    scan_windows_ocr_inner(rgba, width, height, detect_api_keys, detect_balances)
        .unwrap_or_default()
}

#[cfg(windows)]
fn scan_windows_ocr_inner(
    rgba: &[u8],
    width: u32,
    height: u32,
    detect_api_keys: bool,
    detect_balances: bool,
) -> windows::core::Result<Vec<SecretMatch>> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(rgba)?;
    let buffer = writer.DetachBuffer()?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Rgba8,
        width as i32,
        height as i32,
    )?;

    let result = engine.RecognizeAsync(&bitmap)?.get()?;
    let lines = result.Lines()?;
    let mut matches = Vec::new();

    for i in 0..lines.Size()? {
        let line = lines.GetAt(i)?;
        let words = line.Words()?;
        for j in 0..words.Size()? {
            let word = words.GetAt(j)?;
            let text = word.Text()?.to_string();
            if let Some(kind) = classify_text_secret(&text, detect_api_keys, detect_balances) {
                let r = word.BoundingRect()?;
                matches.push(SecretMatch {
                    kind,
                    snippet: text,
                    rect: WindowRect {
                        x: (r.X as i32).saturating_sub(6),
                        y: (r.Y as i32).saturating_sub(4),
                        width: (r.Width as i32) + 12,
                        height: (r.Height as i32) + 8,
                    },
                });
            }
        }
    }

    Ok(matches)
}

#[cfg(not(windows))]
pub fn scan_rgba_for_secrets(
    _rgba: &[u8],
    _width: u32,
    _height: u32,
    _detect_api_keys: bool,
    _detect_balances: bool,
) -> Vec<SecretMatch> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_text_secret_api_keys() {
        assert_eq!(
            classify_text_secret("OPENAI_KEY=sk-live-9f8a4c21e0ab12", true, false),
            Some(SecretKind::ApiKey)
        );
        assert_eq!(
            classify_text_secret("ghp_1234567890abcdefghij1234", true, false),
            Some(SecretKind::ApiKey)
        );
        assert_eq!(classify_text_secret("APP_ENV=production", true, true), None);
    }

    #[test]
    fn test_classify_text_secret_currency_balances() {
        assert_eq!(
            classify_text_secret("Saldo: Rp 42.850.000", false, true),
            Some(SecretKind::CurrencyBalance)
        );
        assert_eq!(
            classify_text_secret("Total $12,450.00", false, true),
            Some(SecretKind::CurrencyBalance)
        );
        assert_eq!(
            classify_text_secret("Saldo: Rp 42.850.000", true, false),
            None
        );
    }
}
