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
            r"(?i)\b(sk-(?:live-|proj-)?[a-z0-9_-]{8,}|ghp_[a-z0-9]{16,}|github_pat_[a-z0-9_]{16,}|AIza[0-9A-Za-z_-]{16,}|AKIA[0-9A-Z]{16}|Bearer\s+[a-z0-9._-]{12,}|eyJ[a-zA-Z0-9_-]{10,}\.[a-zA-Z0-9_-]{10,})\b",
        )
        .expect("valid api_key regex"),
        currency: Regex::new(
            r"(?i)(?:(?:Rp\.?|IDR)\s*\d{1,3}(?:[.,]\d{3})+(?:[.,]\d{2})?|\$\s*\d{1,3}(?:,\d{3})+(?:\.\d{2})?)",
        )
        .expect("valid currency regex"),
    })
}

/// Pure-Rust classifier for single strings / tests.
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

/// Matches multi-word secrets across a full OCR line (such as `"Rp 42.850.000"` or `"Bearer sk-..."`)
/// and merges the bounding boxes of all participating OCR words.
pub fn find_secret_spans_in_line(
    line_text: &str,
    words: &[(String, WindowRect)],
    detect_api_keys: bool,
    detect_balances: bool,
) -> Vec<SecretMatch> {
    if (!detect_api_keys && !detect_balances) || line_text.is_empty() || words.is_empty() {
        return Vec::new();
    }

    // Map each word sequentially onto its byte span in `line_text`
    let mut positioned: Vec<(usize, usize, WindowRect)> = Vec::with_capacity(words.len());
    let mut cursor = 0usize;
    for (w_text, w_rect) in words {
        if w_text.is_empty() {
            continue;
        }
        if let Some(rel) = line_text[cursor..].find(w_text.as_str()) {
            let start = cursor + rel;
            let end = start + w_text.len();
            positioned.push((start, end, *w_rect));
            cursor = end;
        }
    }

    if positioned.is_empty() {
        return Vec::new();
    }

    let p = patterns();
    let mut results = Vec::new();

    let mut collect_for_regex = |re: &Regex, kind: SecretKind| {
        for m in re.find_iter(line_text) {
            let m_start = m.start();
            let m_end = m.end();
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            let mut found_any = false;

            for &(w_start, w_end, rect) in &positioned {
                // Overlap check between [m_start, m_end) and [w_start, w_end)
                if w_end > m_start && w_start < m_end {
                    min_x = min_x.min(rect.x);
                    min_y = min_y.min(rect.y);
                    max_x = max_x.max(rect.x + rect.width);
                    max_y = max_y.max(rect.y + rect.height);
                    found_any = true;
                }
            }

            if found_any && max_x > min_x && max_y > min_y {
                results.push(SecretMatch {
                    kind: kind.clone(),
                    snippet: m.as_str().to_string(),
                    rect: WindowRect {
                        x: min_x.saturating_sub(6),
                        y: min_y.saturating_sub(4),
                        width: (max_x - min_x) + 12,
                        height: (max_y - min_y) + 8,
                    },
                });
            }
        }
    };

    if detect_api_keys {
        collect_for_regex(&p.api_key, SecretKind::ApiKey);
    }
    if detect_balances {
        collect_for_regex(&p.currency, SecretKind::CurrencyBalance);
    }

    results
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
        let line_text = line.Text()?.to_string();
        let words = line.Words()?;
        let word_count = words.Size()?;
        let mut line_words = Vec::with_capacity(word_count as usize);

        for j in 0..word_count {
            let word = words.GetAt(j)?;
            let text = word.Text()?.to_string();
            let r = word.BoundingRect()?;
            line_words.push((
                text,
                WindowRect {
                    x: r.X as i32,
                    y: r.Y as i32,
                    width: r.Width as i32,
                    height: r.Height as i32,
                },
            ));
        }

        let mut line_hits =
            find_secret_spans_in_line(&line_text, &line_words, detect_api_keys, detect_balances);
        matches.append(&mut line_hits);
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
    fn test_find_secret_spans_multiword_rupiah_balance() {
        let words = vec![
            (
                "Saldo:".into(),
                WindowRect {
                    x: 10,
                    y: 20,
                    width: 50,
                    height: 18,
                },
            ),
            (
                "Rp".into(),
                WindowRect {
                    x: 68,
                    y: 20,
                    width: 24,
                    height: 18,
                },
            ),
            (
                "42.850.000".into(),
                WindowRect {
                    x: 98,
                    y: 20,
                    width: 92,
                    height: 18,
                },
            ),
        ];

        let hits = find_secret_spans_in_line("Saldo: Rp 42.850.000", &words, true, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, SecretKind::CurrencyBalance);
        assert!(hits[0].rect.x <= 68);
        assert!(hits[0].rect.x + hits[0].rect.width >= 190);
    }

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
