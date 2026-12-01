//! Language selection and automatic locale detection for `deepseek-pet`.

/// CLI language override. `Auto` detects the terminal/OS locale and falls back to English.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum LanguageOption {
    #[default]
    Auto,
    En,
    Zh,
}

/// Active UI and dialogue language for a `deepseek-pet` session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    En,
    Zh,
}

impl LanguageOption {
    pub fn resolve(self) -> Language {
        match self {
            Self::Auto => Language::detect(),
            Self::En => Language::En,
            Self::Zh => Language::Zh,
        }
    }
}

impl Language {
    /// Detect the user's preferred language from POSIX locale environment variables
    /// (`LC_ALL`, `LC_MESSAGES`, `LANGUAGE`, `LANG`), falling back to the OS UI
    /// preferred languages on macOS/Windows and finally English.
    pub fn detect() -> Self {
        detect_with(|key| std::env::var(key).ok(), os_preferred_languages)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParsedTag {
    Supported(Language),
    Posix,
    Other,
}

fn parse_tag(raw: &str) -> Option<ParsedTag> {
    let token = raw.trim();
    if token.is_empty() {
        return None;
    }
    let without_modifier = token.split('@').next().unwrap_or(token);
    let base = without_modifier
        .split('.')
        .next()
        .unwrap_or(without_modifier)
        .trim();
    if base.is_empty() {
        return None;
    }
    // macOS terminals sometimes export `LANG=UTF-8` without a language subtag.
    if base.eq_ignore_ascii_case("utf-8") || base.eq_ignore_ascii_case("utf8") {
        return None;
    }
    let primary = base.split(['_', '-']).next().unwrap_or(base);
    if primary.is_empty() || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    if primary.eq_ignore_ascii_case("zh")
        || primary.eq_ignore_ascii_case("cmn")
        || primary.eq_ignore_ascii_case("yue")
        || primary.eq_ignore_ascii_case("chinese")
    {
        return Some(ParsedTag::Supported(Language::Zh));
    }
    if primary.eq_ignore_ascii_case("en") || primary.eq_ignore_ascii_case("english") {
        return Some(ParsedTag::Supported(Language::En));
    }
    if primary.eq_ignore_ascii_case("c") || primary.eq_ignore_ascii_case("posix") {
        return Some(ParsedTag::Posix);
    }
    if (2..=3).contains(&primary.len()) {
        return Some(ParsedTag::Other);
    }
    None
}

fn resolve_single(value: &str) -> Option<Language> {
    match parse_tag(value)? {
        ParsedTag::Supported(lang) => Some(lang),
        ParsedTag::Posix | ParsedTag::Other => Some(Language::En),
    }
}

fn resolve_list<'a>(tags: impl IntoIterator<Item = &'a str>) -> Option<Language> {
    let mut saw_valid = false;
    for tag in tags {
        match parse_tag(tag) {
            Some(ParsedTag::Supported(lang)) => return Some(lang),
            Some(ParsedTag::Posix) => return Some(Language::En),
            Some(ParsedTag::Other) => saw_valid = true,
            None => {}
        }
    }
    saw_valid.then_some(Language::En)
}

fn detect_with(
    mut env: impl FnMut(&str) -> Option<String>,
    os_locales: impl FnOnce() -> Vec<String>,
) -> Language {
    if let Some(val) = env("LC_ALL") {
        if let Some(lang) = resolve_single(&val) {
            return lang;
        }
    }
    if let Some(val) = env("LC_MESSAGES") {
        if let Some(lang) = resolve_single(&val) {
            return lang;
        }
    }
    // Follow GNU gettext semantics: if LANG is explicitly C/POSIX, ignore LANGUAGE.
    let lang_var = env("LANG");
    let lang_tag = lang_var.as_deref().and_then(parse_tag);
    if lang_tag == Some(ParsedTag::Posix) {
        return Language::En;
    }
    if let Some(val) = env("LANGUAGE") {
        if let Some(lang) = resolve_list(val.split(':')) {
            return lang;
        }
    }
    if let Some(tag) = lang_tag {
        return match tag {
            ParsedTag::Supported(lang) => lang,
            ParsedTag::Posix | ParsedTag::Other => Language::En,
        };
    }
    let preferred = os_locales();
    resolve_list(preferred.iter().map(String::as_str)).unwrap_or(Language::En)
}

#[cfg(target_os = "macos")]
fn os_preferred_languages() -> Vec<String> {
    use std::ffi::{c_char, c_void, CStr};

    type CFArrayRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFIndex = isize;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> CFArrayRef;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: CFIndex,
            encoding: u32,
        ) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    let mut result = Vec::new();
    // SAFETY: `CFLocaleCopyPreferredLanguages` returns a newly created CFArray of
    // CFString elements (or null). We read each element as UTF-8 and release the array.
    unsafe {
        let array = CFLocaleCopyPreferredLanguages();
        if array.is_null() {
            return result;
        }
        let count = CFArrayGetCount(array);
        let mut buf = [0 as c_char; 128];
        for idx in 0..count {
            let cf_str = CFArrayGetValueAtIndex(array, idx) as CFStringRef;
            if !cf_str.is_null()
                && CFStringGetCString(
                    cf_str,
                    buf.as_mut_ptr(),
                    buf.len() as CFIndex,
                    K_CF_STRING_ENCODING_UTF8,
                ) != 0
            {
                if let Ok(tag) = CStr::from_ptr(buf.as_ptr()).to_str() {
                    result.push(tag.to_owned());
                }
            }
        }
        CFRelease(array);
    }
    result
}

#[cfg(windows)]
fn os_preferred_languages() -> Vec<String> {
    const MUI_LANGUAGE_NAME: u32 = 0x8;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserPreferredUILanguages(
            dw_flags: u32,
            num_languages: *mut u32,
            languages_buffer: *mut u16,
            buffer_size: *mut u32,
        ) -> i32;
    }

    let mut count = 0u32;
    let mut len = 0u32;
    // SAFETY: Querying required buffer length with a null buffer is explicitly
    // documented by Win32 `GetUserPreferredUILanguages`.
    unsafe {
        if GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut len,
        ) == 0
            || len == 0
        {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buf.as_mut_ptr(), &mut len)
            == 0
        {
            return Vec::new();
        }
        buf.truncate(len as usize);
        buf.split(|&ch| ch == 0)
            .filter(|slice| !slice.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_preferred_languages() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(vars: &[(&str, &str)], os: &[&str]) -> Language {
        detect_with(
            |key| {
                vars.iter()
                    .find(|&&(k, _)| k == key)
                    .map(|&(_, v)| v.to_owned())
            },
            || os.iter().map(|&s| s.to_owned()).collect(),
        )
    }

    #[test]
    fn respects_posix_precedence_and_language_lists() {
        assert_eq!(detect(&[("LANG", "zh_CN.UTF-8")], &[]), Language::Zh);
        assert_eq!(detect(&[("LANG", "zh_TW.UTF-8")], &[]), Language::Zh);
        assert_eq!(detect(&[("LANG", "zh-Hans-CN")], &[]), Language::Zh);
        assert_eq!(detect(&[("LANG", "zh_HK.utf8@euro")], &[]), Language::Zh);
        assert_eq!(detect(&[("LANG", "en_US.UTF-8")], &[]), Language::En);
        assert_eq!(detect(&[("LANG", "ja_JP.UTF-8")], &[]), Language::En);
        assert_eq!(
            detect(&[("LANG", "C.UTF-8")], &["zh-Hans-CN"]),
            Language::En
        );
        assert_eq!(detect(&[("LANG", "POSIX")], &["zh-Hans-CN"]), Language::En);

        // LC_ALL overrides LC_MESSAGES, LANGUAGE, LANG, and OS locale.
        assert_eq!(
            detect(
                &[
                    ("LC_ALL", "en_US.UTF-8"),
                    ("LC_MESSAGES", "zh_CN.UTF-8"),
                    ("LANGUAGE", "zh_CN:zh"),
                    ("LANG", "zh_CN.UTF-8"),
                ],
                &["zh-Hans-CN"],
            ),
            Language::En
        );
        assert_eq!(
            detect(
                &[("LC_ALL", "zh_CN.UTF-8"), ("LANG", "en_US.UTF-8")],
                &["en-US"],
            ),
            Language::Zh
        );

        // LC_MESSAGES overrides LANGUAGE and LANG.
        assert_eq!(
            detect(
                &[
                    ("LC_MESSAGES", "en_GB.UTF-8"),
                    ("LANGUAGE", "zh_CN:zh"),
                    ("LANG", "zh_CN.UTF-8"),
                ],
                &["zh-Hans-CN"],
            ),
            Language::En
        );

        // LANGUAGE overrides non-POSIX LANG and scans in preference order.
        assert_eq!(
            detect(&[("LANGUAGE", "zh_CN:en_US"), ("LANG", "en_US.UTF-8")], &[]),
            Language::Zh
        );
        assert_eq!(
            detect(&[("LANGUAGE", "fr:zh_TW:en"), ("LANG", "en_US.UTF-8")], &[]),
            Language::Zh
        );
        assert_eq!(
            detect(&[("LANGUAGE", "en_US:zh_CN"), ("LANG", "zh_CN.UTF-8")], &[]),
            Language::En
        );
        assert_eq!(
            detect(&[("LANGUAGE", "fr:de"), ("LANG", "zh_CN.UTF-8")], &[]),
            Language::En
        );
        // POSIX/C LANG disables LANGUAGE per GNU gettext.
        assert_eq!(
            detect(&[("LANGUAGE", "zh_CN:zh"), ("LANG", "C.UTF-8")], &[]),
            Language::En
        );
    }

    #[test]
    fn falls_back_to_os_locales_when_env_has_no_language() {
        assert_eq!(detect(&[], &["zh-Hans-CN", "en-US"]), Language::Zh);
        assert_eq!(detect(&[], &["en-US", "zh-Hans-CN"]), Language::En);
        assert_eq!(detect(&[("LANG", "UTF-8")], &["zh-Hans-CN"]), Language::Zh);
        assert_eq!(detect(&[("LANG", ".UTF-8")], &["zh-Hant-TW"]), Language::Zh);
        assert_eq!(detect(&[("LANG", "")], &["ja-JP", "en-US"]), Language::En);
        assert_eq!(detect(&[], &["fr-FR", "de-DE"]), Language::En);
        assert_eq!(detect(&[], &[]), Language::En);
    }

    #[test]
    fn resolves_explicit_cli_overrides() {
        assert_eq!(LanguageOption::En.resolve(), Language::En);
        assert_eq!(LanguageOption::Zh.resolve(), Language::Zh);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_preferred_languages_queries_core_foundation_cleanly() {
        let langs = os_preferred_languages();
        assert!(!langs.is_empty());
        assert!(langs.iter().all(|tag| !tag.is_empty()));
    }
}
