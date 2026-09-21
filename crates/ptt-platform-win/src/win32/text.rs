use windows::Win32::Foundation::LPARAM;
use windows::Win32::Globalization::{LCMAP_SIMPLIFIED_CHINESE, LCMapStringEx};
use windows::core::w;

/// Search-only conversion: catalog names and OCR's exact lexicon stay untouched.
pub fn simplified_chinese(text: &str) -> String {
    if text.is_empty() || text.is_ascii() {
        return text.to_owned();
    }
    let source: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: owned UTF-16 slices outlive both calls; a separate destination
    // is sized by Windows before the write. No sort handle or reserved data.
    let needed = unsafe {
        LCMapStringEx(
            w!("zh-CN"),
            LCMAP_SIMPLIFIED_CHINESE,
            &source,
            None,
            None,
            None,
            LPARAM(0),
        )
    };
    if needed <= 0 {
        return text.to_owned();
    }
    let mut destination = vec![0u16; needed as usize];
    let written = unsafe {
        LCMapStringEx(
            w!("zh-CN"),
            LCMAP_SIMPLIFIED_CHINESE,
            &source,
            Some(&mut destination),
            None,
            None,
            LPARAM(0),
        )
    };
    if written <= 0 {
        return text.to_owned();
    }
    String::from_utf16_lossy(&destination[..written as usize])
}
