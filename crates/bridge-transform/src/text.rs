//! Localization lookup and the text rules swgoh.gg applies to game strings.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

/// One language's strings, keyed by localization key.
#[derive(Debug, Default)]
pub struct Localization {
    strings: HashMap<String, String>,
}

/// Comlink's `/localization` response with `unzip: true`: file name to file text.
#[derive(Debug, Deserialize)]
pub struct LocalizationBundle(HashMap<String, String>);

impl LocalizationBundle {
    /// The strings for `locale` (for example `ENG_US`), or `None` if the bundle has no such file.
    pub fn locale(&self, locale: &str) -> Option<Localization> {
        self.0.get(&format!("Loc_{locale}.txt")).map(|text| Localization::parse(text))
    }
}

impl Localization {
    /// Parses a `Loc_*.txt` file: one `KEY|text` per line, `#` for comments.
    pub fn parse(text: &str) -> Self {
        let strings = text
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('|'))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        Self { strings }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.strings.get(key).map(String::as_str)
    }

    /// The text for `key`, or the key itself when it has no text. swgoh.gg does the same, which is why
    /// its retired datacron sets are named `DATACRON_SET_1_NAME`.
    pub fn get_or_key<'a>(&'a self, key: &'a str) -> &'a str {
        self.get(key).unwrap_or(key)
    }

    /// Every key with its text, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.strings.iter().map(|(key, text)| (key.as_str(), text.as_str()))
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }
}

/// Removes the game's inline markup: `[c]`, `[/c]`, `[-]` and six-digit hex colours such as `[FFFF33]`.
pub fn strip_markup(text: &str) -> Cow<'_, str> {
    if !text.contains('[') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find(']') {
            Some(close) if is_markup_tag(&after[..close]) => rest = &after[close + 1..],
            _ => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Renders the game's inline markup as the HTML swgoh.gg uses in datacron ability descriptions, the
/// one place it keeps formatting instead of dropping it: a coloured run becomes a `<span>`, and the
/// game's line break (a literal backslash-n) becomes `<br />`.
pub fn markup_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find(']').map(|close| (&after[..close], &after[close + 1..])) {
            Some(("-", tail)) => {
                out.push_str("</span>");
                rest = tail;
            }
            Some((tag, tail)) if is_colour(tag) => {
                out.push_str(&format!("<span class=\"locale-text--color\" style=\"color: #{tag};\">"));
                rest = tail;
            }
            Some((tag, tail)) if is_markup_tag(tag) => rest = tail,
            _ => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("\\n", "<br />")
}

fn is_colour(tag: &str) -> bool {
    tag.len() == 6 && tag.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_markup_tag(tag: &str) -> bool {
    matches!(tag, "c" | "/c" | "-" | "b" | "/b" | "i" | "/i") || is_colour(tag)
}

/// The URL slug swgoh.gg derives from a name: accents folded, punctuation dropped, runs of spaces and
/// hyphens collapsed to one hyphen, lowercase. `Clone Sergeant's ARC-170` becomes `clone-sergeants-arc-170`.
pub fn slugify(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut pending_hyphen = false;
    for ch in name.nfkd().filter(char::is_ascii) {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if pending_hyphen && !slug.is_empty() {
                slug.push('-');
            }
            pending_hyphen = false;
            slug.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch.is_ascii_whitespace() {
            pending_hyphen = true;
        }
    }
    slug
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_skips_comments() {
        let loc = Localization::parse("# Start Category\nUNIT_4LOM_NAME|4-LOM\nPIPED|a|b\n\nnot a pair\n");
        assert_eq!(loc.len(), 2);
        assert_eq!(loc.get("UNIT_4LOM_NAME"), Some("4-LOM"));
        assert_eq!(loc.get("PIPED"), Some("a|b"));
        assert_eq!(loc.get_or_key("MISSING_KEY"), "MISSING_KEY");
    }

    #[test]
    fn strips_colour_markup_and_keeps_other_brackets() {
        assert_eq!(strip_markup("[c][FFFF33]Stealth[-][/c] for 2 turns"), "Stealth for 2 turns");
        assert_eq!(strip_markup("[00FF4B]Strength (STR)[-]"), "Strength (STR)");
        assert_eq!(strip_markup("keeps [this] and [unclosed"), "keeps [this] and [unclosed");
    }

    #[test]
    fn renders_markup_as_swgoh_gg_html() {
        assert_eq!(
            markup_to_html(r"prevented.\n\n[c][ffff33]Retaliate:[-][/c] When damaged"),
            r#"prevented.<br /><br /><span class="locale-text--color" style="color: #ffff33;">Retaliate:</span> When damaged"#
        );
        assert_eq!(markup_to_html("plain [text]"), "plain [text]");
    }

    #[test]
    fn slugs_match_swgoh_gg() {
        assert_eq!(slugify("4-LOM"), "4-lom");
        assert_eq!(slugify("Clone Sergeant's ARC-170"), "clone-sergeants-arc-170");
        assert_eq!(slugify("0-0-0"), "0-0-0");
        assert_eq!(slugify("Padmé Amidala"), "padme-amidala");
        assert_eq!(slugify("  Chirrut   Îmwe "), "chirrut-imwe");
    }
}
