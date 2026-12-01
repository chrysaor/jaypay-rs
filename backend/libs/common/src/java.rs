pub fn is_whitespace(character: char) -> bool {
    matches!(character, '\t'..='\r' | '\u{1c}'..='\u{1f}')
        || character.is_whitespace()
            && !matches!(character, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
}

pub fn strip(value: &str) -> &str {
    value.trim_matches(is_whitespace)
}

pub fn is_blank(value: &str) -> bool {
    strip(value).is_empty()
}

pub fn length(value: &str) -> usize {
    value.encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_whitespace_java_strips() {
        assert_eq!(strip(" \t ops-admin \u{2003}"), "ops-admin");
        assert_eq!(strip("\u{a0}reason\u{a0}"), "\u{a0}reason\u{a0}");
        assert_eq!(strip(" \n "), "");
    }

    #[test]
    fn a_text_of_java_whitespace_only_is_blank() {
        assert!(is_blank(""));
        assert!(is_blank(" \t\u{2003}\u{1f}"));
        assert!(!is_blank("\u{a0}"));
        assert!(!is_blank(" k "));
    }

    #[test]
    fn counts_the_utf16_units_java_counts() {
        assert_eq!(length("kim"), 3);
        assert_eq!(length("jürgen"), 6);
        assert_eq!(length("\u{1f600}"), 2);
    }
}
