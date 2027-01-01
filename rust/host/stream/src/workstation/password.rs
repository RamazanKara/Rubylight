//! The words of the small window that comes before Windows asks for the password.
use butterpollo_win_io::workstation::desktop::Words;
use serde_json::Value;
use std::sync::LazyLock;

static WORDS: LazyLock<serde_json::Map<String, Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(
        env!("OUT_DIR"),
        "/work_password.json"
    )))
    .expect("bundled words")
});

/// For a PC in `language`, such as `pt-BR`. English where there is no translation.
pub(super) fn words(language: &str) -> Words {
    let tag = match language {
        // Windows names the script or the region, the files only what differs from the other one.
        "zh-TW" | "zh-HK" | "zh-MO" => "zh_TW",
        "pt-BR" => "pt_BR",
        _ => language.split('-').next().unwrap_or_default(),
    };
    let text = |key: &str| {
        let read = |tag: &str| WORDS.get(tag)?.get(key)?.as_str();
        read(tag).or_else(|| read("en")).unwrap_or_default().into()
    };
    Words {
        title: text("title"),
        text: text("text"),
        button: text("button"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_language_has_all_words_and_the_rest_reads_english() {
        for (tag, _) in WORDS.iter() {
            let words = words(&tag.replace('_', "-"));
            for text in [&words.title, &words.text, &words.button] {
                assert!(!text.is_empty(), "{tag}");
            }
            // The button draws at most this many.
            assert!(words.button.encode_utf16().count() < 128);
        }
        let english = words("en-US");
        assert_eq!(words("nl-NL"), english);
        assert_eq!(words(""), english);
        for other in ["de-AT", "pt-PT", "pt-BR", "zh-CN", "zh-TW", "zh-HK"] {
            assert_ne!(words(other), english, "{other}");
        }
        assert_ne!(words("pt-BR"), words("pt-PT"));
        assert_eq!(words("zh-HK"), words("zh-TW"));
    }
}
