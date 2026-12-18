use alloc::string::String;
use alloc::vec::Vec;

use super::Regex;
use super::plan::SplitPlan;

#[test]
fn compiled_alternatives_preserve_regex_semantics() {
    let alphabet = [
        'a', 'b', 'C', '1', ' ', '\n', '|', '\'', '\u{301}', '\u{17f}', '\u{4e00}',
    ];
    let mut corpus = String::new();
    for a in alphabet {
        for b in alphabet {
            for c in alphabet {
                corpus.extend([a, b, c, '!']);
            }
        }
    }
    for pattern in [
        r"ab|a",
        r"a|ab",
        r"[a|b]+|\|+",
        r"(?i:a)(?-i:b)|(?i:[sc])+",
        r"(?x) a \| b | [c|d]+",
        r"(?:a|ab)c|b+",
        r"(a|b)c|(?i:'s|'ll)",
        r"\p{L}{1,2}|\p{N}{2,4}|[^\p{L}\p{N}]+",
        r"[a-z]*[A-Z]+|[a-z]+",
        r"[a-zA-Z]*[a-z]+|[A-Z]+",
        r"[a-zA-Z]*+[a-z]+|[A-Z]+",
        r"[a-z]?a+|.",
        r"[a-z]?+a+|.",
        r"\s*[\r\n]|\s+(?!\S)|\s+",
        r"a+(?!a)|.",
        r"a++(?!a)|.",
        r"[a-z]+(?i:'s|'ll)?|[^a-z]+",
        r"\p{Han}+|[^\p{Han}]+",
        r"'(?:[sdmt]|ll|ve|re)|\s?\p{L}+|\s?\p{N}+|\s?[^\s\p{L}\p{N}]+",
        r"'(?i:[sdmt]|ll|ve|re)|[^\r\n\p{L}\p{N}]?+\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]++[\r\n]*|\s*[\r\n]|\s+(?!\S)",
        r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+",
        r"[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+(?i:'s|'t|'re|'ve|'m|'ll|'d)?|[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*(?i:'s|'t|'re|'ve|'m|'ll|'d)?|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n/]*|\s*[\r\n]+|\s+(?!\S)",
        r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?[\p{L}\p{M}]+|\p{N}| ?[^\s\p{L}\p{M}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+",
    ] {
        let plan = SplitPlan::new(pattern).unwrap();
        let compiled = Regex::new(pattern).unwrap();
        let reference = fancy_regex::Regex::new(pattern).unwrap();
        for text in [
            corpus.as_str(),
            "aab",
            "abcDEF",
            "\u{301}'ſ",
            " \t ",
            "aa\nb",
            "",
        ] {
            let expected = reference
                .find_iter(text)
                .map(|m| {
                    let m = m.unwrap();
                    (m.start(), m.end())
                })
                .collect::<Vec<_>>();
            assert_eq!(compiled.find_iter(text), expected, "{pattern}: {text:?}");
            assert_eq!(plan.find_iter(text).unwrap(), expected, "{pattern}: {text:?}");
        }
    }
}

#[test]
fn unsupported_expressions_keep_the_original_matcher() {
    for pattern in [
        r"a*|b",
        r"a+?",
        r"(a)\1",
        r"(?<=a)b",
        r"^a|b$",
        r"\b[a-z]+\b",
        r"(?>ab|a)b",
        r"a(?=b)",
        r"(?:ab)+",
        r"a*(?:b|)",
        r"\G.",
    ] {
        assert!(SplitPlan::new(pattern).is_none(), "{pattern}");
        let compiled = Regex::new(pattern).unwrap();
        let reference = fancy_regex::Regex::new(pattern).unwrap();
        let text = "aab ab aba bb";
        let expected = reference
            .find_iter(text)
            .map(|m| {
                let m = m.unwrap();
                (m.start(), m.end())
            })
            .collect::<Vec<_>>();
        assert_eq!(compiled.find_iter(text), expected, "{pattern}");
    }
    let text = "a".repeat(100_000);
    for pattern in [r"a*b", r"a*b|a", r"a+(?!a)|."] {
        let compiled = Regex::new(pattern).unwrap();
        let reference = fancy_regex::Regex::new(pattern).unwrap();
        let expected = reference
            .find_iter(&text)
            .map(|m| {
                let m = m.unwrap();
                (m.start(), m.end())
            })
            .collect::<Vec<_>>();
        assert_eq!(compiled.find_iter(&text), expected, "{pattern}");
    }
}

#[test]
fn unicode_classes_match_the_regex_tables() {
    let mut text = String::new();
    for c in (0..=0x10ffff).filter_map(char::from_u32) {
        text.push(c);
    }
    for pattern in [
        r"(?i:[sk])+|\p{L}+|\p{N}{1,3}|\p{M}+|\s+|[^\s\p{L}\p{N}\p{M}]+",
        r"\p{Lu}*\p{Ll}+|\p{Lo}+|[\r\n]+|.",
    ] {
        let compiled = SplitPlan::new(pattern).unwrap();
        let reference = fancy_regex::Regex::new(pattern).unwrap();
        let expected = reference
            .find_iter(&text)
            .map(|m| {
                let m = m.unwrap();
                (m.start(), m.end())
            })
            .collect::<Vec<_>>();
        assert_eq!(compiled.find_iter(&text).unwrap(), expected, "{pattern}");
    }
}
