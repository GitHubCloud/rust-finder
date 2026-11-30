//! UI language. The active language is app-wide and set once at startup
//! (from the config / system locale) or when the user changes it.
//!
//! Strings live next to their use site as `t!("English", "中文")` pairs, so
//! adding a translation never means hunting through a separate file. The few
//! sentences with placeholders are methods on [`Tr`].

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-CN")]
    ZhHans,
}

impl Lang {
    /// The language's own name, as shown in the language menu.
    pub fn display_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::ZhHans => "简体中文",
        }
    }

    /// Pick the language for a BCP-47 / POSIX locale code (`zh_CN.UTF-8`,
    /// `zh-Hans-CN`, `en_US`, …).
    pub fn for_locale(code: &str) -> Lang {
        let lower = code.to_lowercase();
        if lower.starts_with("zh") {
            Lang::ZhHans
        } else {
            Lang::En
        }
    }

    /// The user's language from the environment, English if unknown.
    pub fn detect() -> Lang {
        std::env::var("LANGUAGE")
            .ok()
            .or_else(|| std::env::var("LANG").ok())
            .map(|v| Self::for_locale(&v))
            .unwrap_or(Lang::En)
    }
}

static ACTIVE: AtomicU8 = AtomicU8::new(0);

/// Switch the UI language (takes effect on the next render).
pub fn set_lang(lang: Lang) {
    ACTIVE.store(
        match lang {
            Lang::En => 0,
            Lang::ZhHans => 1,
        },
        Ordering::Relaxed,
    );
}

/// The active language.
pub fn lang() -> Lang {
    match ACTIVE.load(Ordering::Relaxed) {
        1 => Lang::ZhHans,
        _ => Lang::En,
    }
}

/// Translator for the active language; `t!(en, zh)` is the shorthand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tr(pub Lang);

impl Default for Tr {
    fn default() -> Self {
        Tr(lang())
    }
}

impl Tr {
    pub fn pick(self, en: &'static str, zh: &'static str) -> &'static str {
        match self.0 {
            Lang::En => en,
            Lang::ZhHans => zh,
        }
    }

    // ---- sentences with placeholders -------------------------------------

    pub fn items(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!("{n} item{}", if n == 1 { "" } else { "s" }),
            Lang::ZhHans => format!("{n} 个项目"),
        }
    }

    pub fn selected_suffix(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!(", {n} selected"),
            Lang::ZhHans => format!("，已选 {n} 个"),
        }
    }

    pub fn results_for(self, n: usize, query: &str) -> String {
        match self.0 {
            Lang::En => format!("{n} result{} for “{query}”", if n == 1 { "" } else { "s" }),
            Lang::ZhHans => format!("“{query}”的 {n} 个结果"),
        }
    }

    pub fn items_selected(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!("{n} items selected"),
            Lang::ZhHans => format!("已选中 {n} 个项目"),
        }
    }

    pub fn copied_notice(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!("{} copied — press ⌘V to paste", self.items(n)),
            Lang::ZhHans => format!("已拷贝 {} — 按 ⌘V 粘贴", self.items(n)),
        }
    }

    pub fn cut_notice(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!("{} cut — press ⌘V to move", self.items(n)),
            Lang::ZhHans => format!("已剪切 {} — 按 ⌘V 移动", self.items(n)),
        }
    }

    pub fn verb_count(self, verb_en: &str, verb_zh: &str, n: usize) -> String {
        match self.0 {
            Lang::En => format!("{verb_en} {}", self.items(n)),
            Lang::ZhHans => format!("{verb_zh} {}", self.items(n)),
        }
    }

    pub fn verb_count_to(
        self,
        verb_en: &str,
        verb_zh: &str,
        n: usize,
        target: &std::path::Path,
    ) -> String {
        match self.0 {
            Lang::En => format!("{verb_en} {} to “{}”", self.items(n), target.display()),
            Lang::ZhHans => format!("已{verb_zh} {} 到“{}”", self.items(n), target.display()),
        }
    }

    pub fn trashed(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!("Moved {} to the Trash", self.items(n)),
            Lang::ZhHans => format!("已将 {} 移到废纸篓", self.items(n)),
        }
    }

    pub fn renamed_to(self, name: &str) -> String {
        match self.0 {
            Lang::En => format!("Renamed to “{name}”"),
            Lang::ZhHans => format!("已重命名为“{name}”"),
        }
    }

    pub fn skipped_suffix(self, n: usize) -> String {
        match n {
            0 => String::new(),
            _ => match self.0 {
                Lang::En => format!(" · {n} skipped"),
                Lang::ZhHans => format!(" · {n} 个已跳过"),
            },
        }
    }

    pub fn could_not(self, what_en: &str, what_zh: &str) -> String {
        match self.0 {
            Lang::En => format!("Couldn't {what_en}"),
            Lang::ZhHans => format!("无法{what_zh}"),
        }
    }

    pub fn drag_label(self, n: usize) -> String {
        match self.0 {
            Lang::En => format!("{n} item{}", if n == 1 { "" } else { "s" }),
            Lang::ZhHans => format!("{n} 个项目"),
        }
    }

    /// Finder's default name for a new folder.
    pub fn untitled_folder(self) -> &'static str {
        self.pick("untitled folder", "未命名文件夹")
    }
}

/// Translate a fixed string in the active language.
#[macro_export]
macro_rules! tr {
    ($en:expr, $zh:expr) => {
        $crate::i18n::Tr::default().pick($en, $zh)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_detection() {
        assert_eq!(Lang::for_locale("zh_CN.UTF-8"), Lang::ZhHans);
        assert_eq!(Lang::for_locale("zh-Hans-CN"), Lang::ZhHans);
        assert_eq!(Lang::for_locale("zh_TW"), Lang::ZhHans);
        assert_eq!(Lang::for_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::for_locale("ja_JP"), Lang::En);
    }

    #[test]
    fn plurals_and_placeholders() {
        let en = Tr(Lang::En);
        assert_eq!(en.items(1), "1 item");
        assert_eq!(en.items(2), "2 items");
        assert_eq!(en.copied_notice(3), "3 items copied — press ⌘V to paste");
        let zh = Tr(Lang::ZhHans);
        assert_eq!(zh.items(1), "1 个项目");
        assert_eq!(zh.copied_notice(3), "已拷贝 3 个项目 — 按 ⌘V 粘贴");
        assert_eq!(zh.results_for(5, "apc"), "“apc”的 5 个结果");
        assert_eq!(zh.skipped_suffix(0), "");
        assert_eq!(zh.skipped_suffix(2), " · 2 个已跳过");
        assert_eq!(en.untitled_folder(), "untitled folder");
        assert_eq!(zh.untitled_folder(), "未命名文件夹");
    }

    #[test]
    fn codes_roundtrip() {
        for lang in [Lang::En, Lang::ZhHans] {
            let json = serde_json::to_string(&lang).unwrap();
            assert_eq!(serde_json::from_str::<Lang>(&json).unwrap(), lang);
        }
    }
}
