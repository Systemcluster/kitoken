use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use once_cell::race::OnceBox;
use regex_syntax::hir::{Class, ClassUnicode, HirKind};

const LETTER: u8 = 1;
const NUMBER: u8 = 2;
const SPACE: u8 = 4;
const LOWER: u8 = 8;
const UPPER: u8 = 16;
const MARK: u8 = 32;
const HAN: u8 = 64;

#[derive(Clone, Copy, Debug)]
pub(super) enum Kind {
    WhitespacePrefix,
    Letters,
    Cased,
    MarkedLetters,
}

/// Fused execution for compatible ordered branches proven by the AST compiler.
#[derive(Clone, Copy)]
pub(super) struct SplitScanner {
    kind:           Kind,
    trailing_space: bool,
    slash:          bool,
    number_limit:   usize,
    contractions:   bool,
    classes:        &'static [u8],
}

impl SplitScanner {
    pub(super) fn new(
        kind: Kind, trailing_space: bool, slash: bool, number_limit: usize, contractions: bool,
        han: Option<&ClassUnicode>,
    ) -> Self {
        log::debug!(
            "Compiled fused split scanner: {kind:?}, digits={number_limit}, contractions={contractions}, han={}, slash={slash}, trailing_space={trailing_space}",
            han.is_some()
        );
        static CLASSES: OnceBox<Vec<u8>> = OnceBox::new();
        let classes = CLASSES.get_or_init(|| {
            let mut classes = vec![0; 0x110000];
            for (pattern, flags) in [
                (r"\p{L}", LETTER),
                (r"\p{N}", NUMBER),
                (r"\s", SPACE),
                (r"\p{Ll}", LOWER),
                (r"[\p{Lu}\p{Lt}]", UPPER),
                (r"[\p{Lm}\p{Lo}]", LOWER | UPPER),
                (r"\p{M}", LOWER | UPPER | MARK),
            ] {
                let hir = regex_syntax::Parser::new().parse(pattern).unwrap();
                let HirKind::Class(Class::Unicode(class)) = hir.kind() else {
                    unreachable!();
                };
                for range in class.ranges() {
                    for entry in &mut classes[range.start() as usize..=range.end() as usize] {
                        *entry |= flags;
                    }
                }
            }
            Box::new(classes)
        });
        let classes = if let Some(han) = han {
            // Fusion only passes the complete Han class, so this table is shared.
            static HAN_CLASSES: OnceBox<Vec<u8>> = OnceBox::new();
            HAN_CLASSES.get_or_init(|| {
                let mut classes = classes.to_vec();
                for range in han.ranges() {
                    for entry in &mut classes[range.start() as usize..=range.end() as usize] {
                        *entry = (*entry & !(LOWER | UPPER)) | HAN;
                    }
                }
                Box::new(classes)
            })
        } else {
            classes
        };
        Self {
            kind,
            trailing_space,
            slash,
            number_limit,
            contractions,
            classes,
        }
    }

    #[inline(always)]
    fn at(&self, text: &str, pos: usize) -> (u8, usize) {
        let byte = text.as_bytes()[pos];
        if byte < 128 {
            (self.classes[byte as usize], 1)
        } else {
            let c = text[pos..].chars().next().unwrap();
            (self.classes[c as usize], c.len_utf8())
        }
    }

    #[inline(always)]
    fn run(&self, text: &str, mut pos: usize, flags: u8) -> usize {
        while pos < text.len() {
            let (class, width) = self.at(text, pos);
            if class & flags == 0 {
                break;
            }
            pos += width;
        }
        pos
    }

    #[inline(always)]
    fn contraction(text: &str, pos: usize, insensitive: bool) -> usize {
        let bytes = text.as_bytes();
        if bytes.get(pos) != Some(&b'\'') || pos + 1 == bytes.len() {
            return pos;
        }
        let first = bytes[pos + 1];
        let first = if insensitive {
            first.to_ascii_lowercase()
        } else {
            first
        };
        if matches!(first, b's' | b'd' | b'm' | b't') {
            return pos + 2;
        }
        if insensitive && text[pos + 1..].starts_with('\u{17f}') {
            return pos + 3;
        }
        if let Some(&second) = bytes.get(pos + 2) {
            let second = if insensitive {
                second.to_ascii_lowercase()
            } else {
                second
            };
            if matches!((first, second), (b'l', b'l') | (b'v', b'e') | (b'r', b'e')) {
                return pos + 3;
            }
        }
        pos
    }

    #[inline(always)]
    fn cased_word(&self, text: &str, start: usize, lower_required: bool) -> usize {
        let mut pos = start;
        let mut last_lower = start;
        while pos < text.len() {
            let (class, width) = self.at(text, pos);
            if class & UPPER == 0 {
                break;
            }
            pos += width;
            if class & LOWER != 0 {
                last_lower = pos;
            }
        }
        let end = self.run(text, pos, LOWER);
        if lower_required {
            if end > pos { end } else { last_lower }
        } else if pos > start {
            end
        } else {
            start
        }
    }

    fn end(&self, text: &str, start: usize) -> usize {
        let bytes = text.as_bytes();
        let (class, width) = self.at(text, start);
        if class & HAN != 0 {
            return self.run(text, start, HAN);
        }
        if self.contractions && !matches!(self.kind, Kind::Cased) {
            let end = Self::contraction(text, start, !matches!(self.kind, Kind::WhitespacePrefix));
            if end > start {
                return end;
            }
        }
        if matches!(self.kind, Kind::WhitespacePrefix) {
            let word = if class & SPACE != 0 {
                start + width
            } else {
                start
            };
            for flags in [LETTER, NUMBER] {
                let end = self.run(text, word, flags);
                if end > word {
                    return end;
                }
            }
            let mut end = word;
            while end < text.len() {
                let (class, width) = self.at(text, end);
                if class & (SPACE | LETTER | NUMBER) != 0 {
                    break;
                }
                end += width;
            }
            return if end > word { end } else { start };
        }
        let prefix = class & (LETTER | NUMBER) == 0 && !matches!(bytes[start], b'\r' | b'\n');
        let word = if prefix { start + width } else { start };
        if matches!(self.kind, Kind::Cased) {
            // Alternation priority and optional-prefix backtracking matter for titlecase
            // and characters (marks, modifier/other letters) shared by both case classes.
            for lower_required in [true, false] {
                let end = self.cased_word(text, word, lower_required);
                if end > word {
                    return if self.contractions {
                        Self::contraction(text, end, true)
                    } else {
                        end
                    };
                }
                if prefix {
                    let end = self.cased_word(text, start, lower_required);
                    if end > start {
                        return if self.contractions {
                            Self::contraction(text, end, true)
                        } else {
                            end
                        };
                    }
                }
            }
        } else {
            let flags = LETTER
                | if matches!(self.kind, Kind::MarkedLetters) {
                    MARK
                } else {
                    0
                };
            let end = self.run(text, word, flags);
            if end > word {
                return end;
            }
            if prefix && matches!(self.kind, Kind::MarkedLetters) {
                let end = self.run(text, start, flags);
                if end > start {
                    return end;
                }
            }
        }
        if class & NUMBER != 0 {
            let mut end = start + width;
            for _ in 1..self.number_limit {
                if end == text.len() {
                    break;
                }
                let (class, width) = self.at(text, end);
                if class & NUMBER == 0 {
                    break;
                }
                end += width;
            }
            return end;
        }
        let punct = if bytes[start] == b' ' {
            start + 1
        } else {
            start
        };
        let mut end = punct;
        let excluded = SPACE
            | LETTER
            | NUMBER
            | if matches!(self.kind, Kind::MarkedLetters) {
                MARK
            } else {
                0
            };
        while end < text.len() {
            let (class, width) = self.at(text, end);
            if class & excluded != 0 {
                break;
            }
            end += width;
        }
        if end > punct {
            while end < text.len()
                && (matches!(bytes[end], b'\r' | b'\n') || self.slash && bytes[end] == b'/')
            {
                end += 1;
            }
            return end;
        }
        if class & SPACE != 0 {
            let mut end = start;
            let mut last = start;
            let mut newline = start;
            while end < text.len() {
                let (class, width) = self.at(text, end);
                if class & SPACE == 0 {
                    break;
                }
                last = end;
                end += width;
                if matches!(bytes[last], b'\r' | b'\n') {
                    newline = end;
                }
            }
            if newline > start {
                return newline;
            }
            if end == text.len() {
                return end;
            }
            if last > start {
                return last;
            }
            if self.trailing_space {
                return end;
            }
        }
        start
    }

    pub(super) fn matches<'a>(
        &'a self, text: &'a str,
    ) -> impl Iterator<Item = (usize, usize)> + 'a {
        let mut pos = 0;
        core::iter::from_fn(move || {
            while pos < text.len() {
                let start = pos;
                let end = self.end(text, start);
                if end > start {
                    pos = end;
                    return Some((start, end));
                }
                pos += self.at(text, pos).1;
            }
            None
        })
    }
}

#[derive(Clone)]
pub(super) struct MetaspaceScanner {
    continuations: Vec<(Vec<u8>, bool)>,
    runs_only:     bool,
}

impl MetaspaceScanner {
    pub(super) fn new(pattern: &str) -> Option<Self> {
        const SPACE: &str = "\u{2581}";
        if pattern == "\u{2581}+" {
            return Some(Self {
                continuations: Vec::new(),
                runs_only:     true,
            });
        }
        let body =
            pattern.strip_prefix("\u{2581}*(?:[^\u{2581}]|")?.strip_suffix(")+|\u{2581}+")?;
        let hir = regex_syntax::Parser::new().parse(body).ok()?;
        let alternatives = match hir.kind() {
            HirKind::Alternation(parts) => parts.as_slice(),
            _ => core::slice::from_ref(&hir),
        };
        let mut continuations = Vec::new();
        for alternative in alternatives {
            let parts = match alternative.kind() {
                HirKind::Concat(parts) => parts.as_slice(),
                _ => core::slice::from_ref(alternative),
            };
            let mut bytes = Vec::new();
            let mut unlimited = false;
            for part in parts {
                match part.kind() {
                    HirKind::Literal(literal) => bytes.extend_from_slice(&literal.0),
                    HirKind::Repetition(rep)
                        if bytes.is_empty() && rep.greedy && rep.min > 0 && rep.min <= 1024 =>
                    {
                        let HirKind::Literal(literal) = rep.sub.kind() else {
                            return None;
                        };
                        if &*literal.0 != SPACE.as_bytes()
                            || rep.max.is_some_and(|max| max != rep.min)
                        {
                            return None;
                        }
                        unlimited = rep.max.is_none();
                        for _ in 0..rep.min {
                            bytes.extend_from_slice(SPACE.as_bytes());
                        }
                    }
                    _ => return None,
                }
            }
            if !bytes.starts_with(SPACE.as_bytes()) || unlimited && parts.len() != 1 {
                return None;
            }
            continuations.push((bytes, unlimited));
        }
        Some(Self {
            continuations,
            runs_only: false,
        })
    }

    pub(super) fn find_iter(&self, text: &str) -> Vec<(usize, usize)> {
        let space = "\u{2581}".as_bytes();
        let bytes = text.as_bytes();
        let mut matches = Vec::with_capacity(text.len() / 6);
        let mut start = 0;
        if self.runs_only {
            while let Some(i) = memchr::memmem::find(&bytes[start..], space) {
                start += i;
                let mut end = start + space.len();
                while bytes[end..].starts_with(space) {
                    end += space.len();
                }
                matches.push((start, end));
                start = end;
            }
            return matches;
        }
        while start < text.len() {
            let mut end = start;
            while bytes[end..].starts_with(space) {
                end += space.len();
            }
            loop {
                end += memchr::memmem::find(&bytes[end..], space).unwrap_or(bytes.len() - end);
                let Some((continuation, unlimited)) = self
                    .continuations
                    .iter()
                    .find(|(continuation, _)| bytes[end..].starts_with(continuation))
                else {
                    break;
                };
                end += continuation.len();
                if *unlimited {
                    while bytes[end..].starts_with(space) {
                        end += space.len();
                    }
                }
            }
            matches.push((start, end));
            start = end;
        }
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    const GPT2: &str = r"'(?:[sdmt]|ll|ve|re)|\s?\p{L}+|\s?\p{N}+|\s?[^\s\p{L}\p{N}]+";
    const CL100K: &str = r"'(?i:[sdmt]|ll|ve|re)|[^\r\n\p{L}\p{N}]?+\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]++[\r\n]*|\s*[\r\n]|\s+(?!\S)";
    const LLAMA3: &str = r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+";
    const O200K: &str = r"[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+(?i:'s|'t|'re|'ve|'m|'ll|'d)?|[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*(?i:'s|'t|'re|'ve|'m|'ll|'d)?|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n/]*|\s*[\r\n]+|\s+(?!\S)";
    const QWEN: &str = r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?[\p{L}\p{M}]+|\p{N}| ?[^\s\p{L}\p{M}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+";

    #[test]
    fn scanners_match_regex_boundaries() {
        let alphabet = [
            "a",
            "Z",
            "0",
            "9",
            " ",
            "\t",
            "\r",
            "\n",
            "'",
            "/",
            "!",
            "\u{17f}",
            "\u{301}",
            "\u{1c5}",
            "\u{4e00}",
            "\u{a0}",
            "\u{2160}",
            "\u{1f600}",
        ];
        let mut corpus = String::new();
        for a in alphabet {
            for b in alphabet {
                for c in alphabet {
                    corpus.push_str(a);
                    corpus.push_str(b);
                    corpus.push_str(c);
                    corpus.push('|');
                }
            }
        }
        for pattern in [
            GPT2.into(),
            CL100K.into(),
            LLAMA3.into(),
            O200K.into(),
            O200K.replace(r"[\r\n/]", r"[\r\n]"),
            alloc::format!("{O200K}|\\s+"),
            QWEN.into(),
            O200K
                .replace("(?i:'s|'t|'re|'ve|'m|'ll|'d)?", "")
                .replace(r"\p{N}{1,3}", r"\p{N}"),
            alloc::format!(
                r"\p{{Han}}+|{}",
                O200K
                    .replace(
                        r"[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]",
                        r"[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}&&[^\p{Han}]]"
                    )
                    .replace(
                        r"[\p{Ll}\p{Lm}\p{Lo}\p{M}]",
                        r"[\p{Ll}\p{Lm}\p{Lo}\p{M}&&[^\p{Han}]]"
                    )
            ),
            alloc::format!("(?:{})", LLAMA3.replace(r"\p{L}", r"\p{Letter}")),
            O200K.replace(r"\s*[\r\n]+", r"\s*[\r\n]{1,2}"),
        ] {
            let scanner = super::super::plan::SplitPlan::new(&pattern).unwrap();
            let reference = fancy_regex::Regex::new(&pattern).unwrap();
            for text in [
                corpus.as_str(),
                "We're I'LL it's 'ſ \t  \r\n/  \u{301}A \u{4e00}ABCdef 12345   ",
                "\u{301}",
                "\u{4e00}ABC",
                "  ",
                " \ta",
            ] {
                let expected = reference
                    .find_iter(text)
                    .map(|m| {
                        let m = m.unwrap();
                        (m.start(), m.end())
                    })
                    .collect::<Vec<_>>();
                assert_eq!(scanner.find_iter(text).unwrap(), expected, "{pattern}: {text:?}");
            }
        }
    }

    #[test]
    fn metaspace_scanners_preserve_spanning_pieces() {
        for pattern in [
            "\u{2581}+",
            "\u{2581}*(?:[^\u{2581}]|\u{2581}{1}</)+|\u{2581}+",
            "\u{2581}*(?:[^\u{2581}]|\u{2581}{1}a\\|b|\u{2581}{2,})+|\u{2581}+",
        ] {
            let scanner = MetaspaceScanner::new(pattern).unwrap();
            let reference = fancy_regex::Regex::new(pattern).unwrap();
            for text in [
                "",
                "word",
                "\u{2581}",
                "\u{2581}\u{2581}",
                "word\u{2581}</tag>\u{2581}next",
                "a\u{2581}a|b\u{2581}c\u{2581}\u{2581}d\n",
                "\u{2581}\u{2581}</\u{2581}next\u{2581}",
            ] {
                let expected = reference
                    .find_iter(text)
                    .map(|m| {
                        let m = m.unwrap();
                        (m.start(), m.end())
                    })
                    .collect::<Vec<_>>();
                assert_eq!(scanner.find_iter(text), expected, "{pattern}: {text:?}");
            }
        }
    }
}
