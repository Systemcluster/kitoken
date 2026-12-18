//! Ordered, non-nullable regex alternatives compiled into character-run scanners.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use alloc::{format, vec};

use fancy_regex::{Expr, LookAround};
use hashbrown::HashMap;
use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, HirKind};

use super::split::{Kind, SplitScanner};

type Mask = u64;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Run {
    class:  Mask,
    min:    usize,
    max:    usize,
    atomic: bool,
}

#[derive(PartialEq, Eq)]
struct Literals {
    first: Mask,
    paths: Box<[Box<[Mask]>]>,
}

#[derive(PartialEq, Eq)]
enum Body {
    Run(Run),
    Pair(Run, Run),
    Literals(Literals),
}

#[derive(PartialEq, Eq)]
struct Branch {
    first:  Mask,
    prefix: Option<Run>,
    body:   Body,
    suffix: Option<Literals>,
    not:    Mask,
}

/// Immutable lookup data is shared by clones; no input text or matching state is retained.
#[derive(Clone)]
pub(super) struct SplitPlan(Plan);

#[derive(Clone)]
enum Plan {
    Fused(SplitScanner),
    Runs(Arc<RunPlan>),
}

struct RunPlan {
    branches:    Box<[Branch]>,
    class_count: u32,
    ascii:       [Mask; 128],
    page_index:  Box<[u16]>,
    pages:       Box<[Mask]>,
    needles:     Option<Box<[u8]>>,
}

#[derive(Default)]
struct Compiler {
    classes: Vec<ClassUnicode>,
}

impl SplitPlan {
    pub(super) fn new(pattern: &str) -> Option<Self> {
        let tree = Expr::parse_tree(pattern).ok()?;
        if !tree.backrefs.is_empty() || tree.contains_subroutines {
            return None;
        }
        let mut compiler = Compiler::default();
        let expr = ungroup(&tree.expr);
        let alternatives = match expr {
            Expr::Alt(alternatives) => alternatives.as_slice(),
            _ => core::slice::from_ref(expr),
        };
        if alternatives.len() > 32 {
            return None;
        }
        let branches = alternatives
            .iter()
            .map(|expr| compiler.branch(expr))
            .collect::<Option<Vec<_>>>()?;
        if let Some(scanner) = compiler.fuse(&branches) {
            return Some(Self(Plan::Fused(scanner)));
        }
        if compiler.classes.len() + branches.len() > Mask::BITS as usize {
            return None;
        }
        let class_count = compiler.classes.len() as u32;
        let mut table = vec![0; 0x110000];
        for (i, class) in compiler.classes.iter().enumerate() {
            for range in class.ranges() {
                for flags in &mut table[range.start() as usize..=range.end() as usize] {
                    *flags |= 1 << i;
                }
            }
        }
        for (i, branch) in branches.iter().enumerate() {
            for flags in &mut table {
                if *flags & branch.first != 0 {
                    *flags |= 1 << (class_count as usize + i);
                }
            }
        }
        let ascii = core::array::from_fn(|i| table[i]);
        let mut pages = Vec::new();
        let mut interned = HashMap::new();
        let page_index = table
            .as_chunks::<256>()
            .0
            .iter()
            .map(|page| {
                *interned.entry(page).or_insert_with(|| {
                    let index = (pages.len() / 256) as u16;
                    pages.extend_from_slice(page);
                    index
                })
            })
            .collect();
        let needles = if table[128..].iter().all(|flags| flags >> class_count == 0) {
            let needles = ascii
                .iter()
                .enumerate()
                .filter(|(_, flags)| **flags >> class_count != 0)
                .map(|(i, _)| i as u8)
                .collect::<Vec<_>>();
            (1..=3).contains(&needles.len()).then(|| needles.into_boxed_slice())
        } else {
            None
        };
        let runs = RunPlan {
            branches: branches.into_boxed_slice(),
            class_count,
            ascii,
            page_index,
            pages: pages.into_boxed_slice(),
            needles,
        };
        Some(Self(Plan::Runs(Arc::new(runs))))
    }

    pub(super) fn fused_matches<'a>(
        &'a self, text: &'a str,
    ) -> Option<impl Iterator<Item = (usize, usize)> + 'a> {
        match &self.0 {
            Plan::Fused(scanner) => Some(scanner.matches(text)),
            Plan::Runs(_) => None,
        }
    }

    pub(super) fn find_iter(&self, text: &str) -> Option<Vec<(usize, usize)>> {
        match &self.0 {
            Plan::Fused(scanner) => {
                let mut matches = Vec::with_capacity(text.len() / 6);
                matches.extend(scanner.matches(text));
                Some(matches)
            }
            Plan::Runs(runs) => runs.find_iter(text),
        }
    }
}

fn ungroup(mut expr: &Expr) -> &Expr {
    while let Expr::Group(child) = expr {
        expr = child;
    }
    expr
}

impl Compiler {
    fn matches(&self, branch: &Branch, pattern: &str) -> bool {
        let Ok(tree) = Expr::parse_tree(pattern) else {
            return false;
        };
        let mut compiler = Self {
            classes: self.classes.clone(),
        };
        // Intern into the same class IDs so syntax aliases compare by Unicode sets.
        compiler.branch(&tree.expr).is_some_and(|expected| *branch == expected)
    }

    fn fuse(&self, branches: &[Branch]) -> Option<SplitScanner> {
        if !(4..=8).contains(&branches.len()) {
            return None;
        }
        if let [contraction, letters, numbers, punctuation] = branches
            && self.matches(contraction, r"'(?:[sdmt]|ll|ve|re)")
            && self.matches(letters, r"\s?\p{L}+")
            && self.matches(numbers, r"\s?\p{N}+")
            && self.matches(punctuation, r"\s?[^\s\p{L}\p{N}]+")
        {
            return Some(SplitScanner::new(Kind::WhitespacePrefix, false, false, 0, true, None));
        }
        let trailing_space = self.matches(branches.last()?, r"\s+");
        let branches = &branches[..branches.len() - usize::from(trailing_space)];
        let [words @ .., numbers, punctuation, newline, whitespace] = branches else {
            return None;
        };
        if !self.matches(whitespace, r"\s+(?!\S)")
            || !(self.matches(newline, r"\s*[\r\n]+") || self.matches(newline, r"\s*[\r\n]"))
        {
            return None;
        }
        let number_limit = if self.matches(numbers, r"\p{N}{1,3}") {
            3
        } else if self.matches(numbers, r"\p{N}") {
            1
        } else {
            return None;
        };
        let (words, han) = if let [han, words @ ..] = words
            && self.matches(han, r"\p{Han}+")
        {
            let Body::Run(run) = &han.body else {
                return None;
            };
            (words, Some(&self.classes[run.class.trailing_zeros() as usize]))
        } else {
            (words, None)
        };
        let [first, second] = words else {
            return None;
        };
        let prefix = r"[^\r\n\p{L}\p{N}]?";
        let (kind, contractions) = if han.is_none()
            && (self.matches(first, r"'(?i:[sdmt]|ll|ve|re)")
                || self.matches(first, r"(?i:'s|'t|'re|'ve|'m|'ll|'d)"))
        {
            if self.matches(second, &format!(r"{prefix}\p{{L}}+"))
                || self.matches(second, &format!(r"{prefix}+\p{{L}}+"))
            {
                (Kind::Letters, true)
            } else if self.matches(second, &format!(r"{prefix}[\p{{L}}\p{{M}}]+")) {
                (Kind::MarkedLetters, true)
            } else {
                return None;
            }
        } else {
            let upper = if han.is_some() {
                r"[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}&&[^\p{Han}]]"
            } else {
                r"[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]"
            };
            let lower = if han.is_some() {
                r"[\p{Ll}\p{Lm}\p{Lo}\p{M}&&[^\p{Han}]]"
            } else {
                r"[\p{Ll}\p{Lm}\p{Lo}\p{M}]"
            };
            let contractions =
                ["", "(?i:'s|'t|'re|'ve|'m|'ll|'d)?"].into_iter().find(|suffix| {
                    self.matches(first, &format!("{prefix}{upper}*{lower}+{suffix}"))
                        && self.matches(second, &format!("{prefix}{upper}+{lower}*{suffix}"))
                })?;
            (Kind::Cased, !contractions.is_empty())
        };
        let punct = if matches!(kind, Kind::MarkedLetters) {
            r"[^\s\p{L}\p{M}\p{N}]"
        } else {
            r"[^\s\p{L}\p{N}]"
        };
        let slash = if self.matches(punctuation, &format!(r" ?{punct}+[\r\n]*"))
            || self.matches(punctuation, &format!(r" ?{punct}++[\r\n]*"))
        {
            false
        } else if self.matches(punctuation, &format!(r" ?{punct}+[\r\n/]*")) {
            true
        } else {
            return None;
        };
        Some(SplitScanner::new(kind, trailing_space, slash, number_limit, contractions, han))
    }

    fn class(&mut self, expr: &Expr) -> Option<Mask> {
        let (pattern, casei) = match ungroup(expr) {
            Expr::Literal { val, casei } if val.chars().count() == 1 => {
                (regex_syntax::escape(val), *casei)
            }
            Expr::Delegate { inner, casei } => (inner.clone(), *casei),
            Expr::Any { newline, crlf } => (
                if *newline {
                    r"[\s\S]"
                } else if *crlf {
                    r"[^\r\n]"
                } else {
                    r"[^\n]"
                }
                .into(),
                false,
            ),
            _ => return None,
        };
        let hir = regex_syntax::ParserBuilder::new()
            .case_insensitive(casei)
            .build()
            .parse(&pattern)
            .ok()?;
        let class = match hir.kind() {
            HirKind::Class(Class::Unicode(class)) => class.clone(),
            HirKind::Literal(literal) => {
                let text = core::str::from_utf8(&literal.0).ok()?;
                let mut chars = text.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                ClassUnicode::new([ClassUnicodeRange::new(c, c)])
            }
            _ => return None,
        };
        let index = match self.classes.iter().position(|existing| existing == &class) {
            Some(index) => index,
            None if self.classes.len() < 63 => {
                self.classes.push(class);
                self.classes.len() - 1
            }
            None => return None,
        };
        Some(1 << index)
    }

    fn run(&mut self, expr: &Expr) -> Option<Run> {
        let (expr, atomic) = match ungroup(expr) {
            Expr::AtomicGroup(child) => (ungroup(child), true),
            expr => (expr, false),
        };
        if let Expr::Repeat {
            child,
            lo,
            hi,
            greedy: true,
        } = expr
        {
            Some(Run {
                class: self.class(child)?,
                min: *lo,
                max: *hi,
                atomic,
            })
        } else {
            Some(Run {
                class: self.class(expr)?,
                min: 1,
                max: 1,
                atomic,
            })
        }
    }

    fn literals(&mut self, expr: &Expr) -> Option<Literals> {
        fn expand(compiler: &mut Compiler, expr: &Expr) -> Option<Vec<Vec<Mask>>> {
            match ungroup(expr) {
                Expr::Alt(alternatives) => {
                    let mut paths = Vec::new();
                    for child in alternatives {
                        paths.extend(expand(compiler, child)?);
                        if paths.len() > 32 {
                            return None;
                        }
                    }
                    Some(paths)
                }
                Expr::Concat(parts) => {
                    let mut paths = vec![Vec::new()];
                    for part in parts {
                        let next = expand(compiler, part)?;
                        if paths.len() * next.len() > 32 {
                            return None;
                        }
                        let mut joined = Vec::new();
                        for prefix in &paths {
                            for suffix in &next {
                                if prefix.len() + suffix.len() > 16 {
                                    return None;
                                }
                                let mut path = prefix.clone();
                                path.extend_from_slice(suffix);
                                joined.push(path);
                            }
                        }
                        paths = joined;
                    }
                    Some(paths)
                }
                Expr::Literal { val, casei } if val.chars().count() > 1 => {
                    let mut path = Vec::new();
                    for c in val.chars() {
                        if path.len() == 16 {
                            return None;
                        }
                        path.push(compiler.class(&Expr::Literal {
                            val:   format!("{c}"),
                            casei: *casei,
                        })?);
                    }
                    Some(vec![path])
                }
                expr => Some(vec![vec![compiler.class(expr)?]]),
            }
        }
        let paths = expand(self, expr)?;
        if paths.is_empty() || paths.iter().any(Vec::is_empty) {
            return None;
        }
        Some(Literals {
            first: paths.iter().fold(0, |mask, path| mask | path[0]),
            paths: paths.into_iter().map(Vec::into_boxed_slice).collect(),
        })
    }

    fn branch(&mut self, expr: &Expr) -> Option<Branch> {
        fn flatten<'a>(expr: &'a Expr, parts: &mut Vec<&'a Expr>) {
            match ungroup(expr) {
                Expr::Concat(children) => {
                    for child in children {
                        flatten(child, parts);
                    }
                }
                expr => parts.push(expr),
            }
        }
        let mut parts = Vec::new();
        flatten(expr, &mut parts);
        let mut not = 0;
        let mut suffix = None;
        if let Some(Expr::LookAround(child, LookAround::LookAheadNeg)) = parts.last().copied() {
            not = self.class(child)?;
            parts.pop();
        }
        if let Some(Expr::Repeat {
            child,
            lo: 0,
            hi: 1,
            greedy: true,
        }) = parts.last().copied()
            && self.run(child).is_none()
        {
            suffix = Some(self.literals(child)?);
            parts.pop();
        }
        let prefix = if parts.len() > 1
            && let Some(run @ Run { min: 0, max: 1, .. }) = self.run(parts[0])
        {
            parts.remove(0);
            Some(run)
        } else {
            None
        };
        let body = match parts.as_slice() {
            [expr] => self
                .run(expr)
                .map(Body::Run)
                .or_else(|| self.literals(expr).map(Body::Literals))?,
            [a, b] if self.run(a).is_some() && self.run(b).is_some() => {
                let a = self.run(a)?;
                let b = self.run(b)?;
                // With a non-failing suffix and at most one required tail character,
                // greedy backtracking reduces to one reverse search, never a VM.
                if b.min > 1 || not != 0 {
                    return None;
                }
                Body::Pair(a, b)
            }
            _ if prefix.is_none() && suffix.is_none() && not == 0 => {
                Body::Literals(self.literals(expr)?)
            }
            _ => return None,
        };
        let first = match &body {
            Body::Run(run) if run.min > 0 => run.class,
            Body::Pair(a, b) if a.min > 0 || b.min > 0 => {
                a.class | if a.min == 0 { b.class } else { 0 }
            }
            Body::Literals(literals) if not == 0 => literals.first,
            _ => return None,
        } | prefix.map_or(0, |run| run.class);
        if not != 0 && suffix.is_some() {
            return None;
        }
        Some(Branch {
            first,
            prefix,
            body,
            suffix,
            not,
        })
    }
}

impl RunPlan {
    #[inline(always)]
    fn at(&self, text: &str, pos: usize) -> (Mask, usize) {
        let byte = text.as_bytes()[pos];
        if byte < 128 {
            (self.ascii[byte as usize], 1)
        } else {
            let c = text[pos..].chars().next().unwrap();
            let index = c as usize;
            (
                self.pages[usize::from(self.page_index[index >> 8]) * 256 + (index & 255)],
                c.len_utf8(),
            )
        }
    }

    #[inline(always)]
    fn run(
        &self, text: &str, start: usize, run: Run, furthest: &mut usize,
    ) -> Option<(usize, usize)> {
        let mut end = start;
        for _ in 0..run.min {
            if end == text.len() {
                *furthest = (*furthest).max(end);
                return None;
            }
            let (flags, width) = self.at(text, end);
            if flags & run.class == 0 {
                *furthest = (*furthest).max(end);
                return None;
            }
            end += width;
        }
        let floor = end;
        if run.max == usize::MAX {
            while end < text.len() {
                let (flags, width) = self.at(text, end);
                if flags & run.class == 0 {
                    break;
                }
                end += width;
            }
        } else {
            for _ in run.min..run.max {
                if end == text.len() {
                    break;
                }
                let (flags, width) = self.at(text, end);
                if flags & run.class == 0 {
                    break;
                }
                end += width;
            }
        }
        Some((end, floor))
    }

    #[inline(always)]
    fn literals(&self, text: &str, start: usize, literals: &Literals) -> Option<usize> {
        if start == text.len() || self.at(text, start).0 & literals.first == 0 {
            return None;
        }
        'alternative: for path in &literals.paths {
            let mut end = start;
            for class in path {
                if end == text.len() {
                    continue 'alternative;
                }
                let (flags, width) = self.at(text, end);
                if flags & class == 0 {
                    continue 'alternative;
                }
                end += width;
            }
            return Some(end);
        }
        None
    }

    #[inline(always)]
    fn body(
        &self, text: &str, start: usize, branch: &Branch, furthest: &mut usize,
    ) -> Option<usize> {
        let mut end = match &branch.body {
            Body::Run(run) => {
                let (mut end, floor) = self.run(text, start, *run, furthest)?;
                if branch.not != 0 {
                    *furthest = (*furthest).max(end);
                }
                while branch.not != 0 && end < text.len() && self.at(text, end).0 & branch.not != 0
                {
                    if run.atomic || end == floor {
                        return None;
                    }
                    end -= text[..end].chars().next_back().unwrap().len_utf8();
                }
                end
            }
            Body::Pair(a, b) => {
                let (mut end, floor) = self.run(text, start, *a, furthest)?;
                if let Some((end, _)) = self.run(text, end, *b, furthest) {
                    end
                } else {
                    *furthest = (*furthest).max(end);
                    if a.atomic {
                        return None;
                    }
                    loop {
                        if end == floor {
                            return None;
                        }
                        let prior = end - text[..end].chars().next_back().unwrap().len_utf8();
                        if self.at(text, prior).0 & b.class != 0 {
                            break;
                        }
                        end = prior;
                    }
                    end
                }
            }
            Body::Literals(literals) => self.literals(text, start, literals)?,
        };
        if let Some(suffix) = &branch.suffix {
            end = self.literals(text, end, suffix).unwrap_or(end);
        }
        Some(end)
    }

    #[inline(always)]
    fn branch(
        &self, text: &str, start: usize, flags: Mask, width: usize, branch: &Branch,
        furthest: &mut usize,
    ) -> Option<usize> {
        if let Some(prefix) = branch.prefix
            && flags & prefix.class != 0
        {
            let end = self.body(text, start + width, branch, furthest);
            if end.is_some() || prefix.atomic {
                return end;
            }
        }
        self.body(text, start, branch, furthest)
    }

    fn find_iter(&self, text: &str) -> Option<Vec<(usize, usize)>> {
        let mut matches = Vec::with_capacity(text.len() / 6);
        let mut pos = 0;
        let mut work = 0usize;
        while pos < text.len() {
            if let Some(needles) = &self.needles {
                let remaining = &text.as_bytes()[pos..];
                let next = match needles.as_ref() {
                    [a] => memchr::memchr(*a, remaining),
                    [a, b] => memchr::memchr2(*a, *b, remaining),
                    [a, b, c] => memchr::memchr3(*a, *b, *c, remaining),
                    _ => unreachable!(),
                };
                let Some(next) = next else { break };
                pos += next;
            }
            let (flags, width) = self.at(text, pos);
            let mut candidates = flags >> self.class_count;
            let mut end = None;
            let mut furthest = pos;
            while candidates != 0 {
                let index = candidates.trailing_zeros() as usize;
                if let Some(found) =
                    self.branch(text, pos, flags, width, &self.branches[index], &mut furthest)
                {
                    end = Some(found);
                    break;
                }
                candidates &= candidates - 1;
            }
            // Repeated failed starts (a*b on a long run of a's) must not turn
            // a linear regex-engine search into a quadratic scanner search.
            work = work.saturating_add(furthest - pos);
            if work > text.len().saturating_mul(8) {
                return None;
            }
            if let Some(end) = end {
                matches.push((pos, end));
                pos = end;
            } else {
                pos += width;
            }
        }
        Some(matches)
    }
}
