//! Regex wrapper for different regex engines with serialization support.

use core::fmt::{Debug, Display};
use core::ops::Deref;

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

mod plan;
mod split;
use plan::SplitPlan;
#[cfg(test)]
mod plan_tests;
use split::MetaspaceScanner;

#[cfg(feature = "serialization")]
use serde::{Deserialize, Serialize};

/// Regex error type.
#[derive(thiserror::Error)]
pub struct RegexError(pub String);
impl Display for RegexError {
    #[inline(always)]
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        Debug::fmt(&self.0, f)
    }
}
impl Debug for RegexError {
    #[inline(never)]
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.debug_tuple("RegexError").field(&self.0).finish()
    }
}

/// Regex wrapper with serialization support.
#[derive(Clone)]
pub struct Regex {
    pub(crate) pattern: String,
    pub(crate) regex:   fancy_regex::Regex,
    metaspace:          Option<MetaspaceScanner>,
    plan:               Option<SplitPlan>,
}
#[allow(dead_code)]
impl Regex {
    #[inline(always)]
    pub fn new(pattern: &str) -> Result<Self, RegexError> {
        let regex = fancy_regex::Regex::new(pattern).map_err(|e| RegexError(e.to_string()))?;
        let metaspace = MetaspaceScanner::new(pattern);
        let plan = if metaspace.is_none() {
            SplitPlan::new(pattern)
        } else {
            None
        };
        Ok(Self {
            pattern: pattern.to_string(),
            regex,
            metaspace,
            plan,
        })
    }

    #[inline(always)]
    pub(crate) fn fused_matches<'a>(
        &'a self, text: &'a str,
    ) -> Option<impl Iterator<Item = (usize, usize)> + 'a> {
        self.plan.as_ref()?.fused_matches(text)
    }

    #[inline(always)]
    pub(crate) fn find_iter(&self, text: &str) -> Vec<(usize, usize)> {
        if let Some(scanner) = &self.metaspace {
            return scanner.find_iter(text);
        }
        if let Some(plan) = &self.plan
            && let Some(matches) = plan.find_iter(text)
        {
            return matches;
        }
        self.regex
            .find_iter(text)
            .map(|m| m.unwrap())
            .map(|m| (m.start(), m.end()))
            .collect()
    }

    #[inline(always)]
    pub(crate) fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.regex.find(text).unwrap().map(|mat| (mat.start(), mat.end()))
    }

    #[inline(always)]
    pub(crate) fn replace_all(&self, text: &str, replace: &str) -> String {
        self.regex.replace_all(text, replace).into_owned()
    }

    #[inline(always)]
    pub(crate) fn escape(&self) -> Cow<'_, str> {
        fancy_regex::escape(&self.pattern)
    }
}
impl PartialEq for Regex {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}
impl Eq for Regex {}
impl Deref for Regex {
    type Target = str;

    #[inline(always)]
    fn deref(&self) -> &str {
        &self.pattern
    }
}
impl AsRef<str> for Regex {
    #[inline(always)]
    fn as_ref(&self) -> &str {
        self.deref()
    }
}
impl Display for Regex {
    #[inline(always)]
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        Display::fmt(&self.pattern, f)
    }
}
impl Debug for Regex {
    #[inline(never)]
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.debug_tuple("Regex").field(&self.pattern).finish()
    }
}
impl TryFrom<String> for Regex {
    type Error = RegexError;

    #[inline(always)]
    fn try_from(pattern: String) -> Result<Self, Self::Error> {
        Self::new(&pattern)
    }
}
impl TryFrom<&str> for Regex {
    type Error = RegexError;

    #[inline(always)]
    fn try_from(pattern: &str) -> Result<Self, Self::Error> {
        Self::new(pattern)
    }
}

#[cfg(feature = "serialization")]
impl Serialize for Regex {
    #[inline(always)]
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.pattern)
    }
}

#[cfg(feature = "serialization")]
impl<'de> Deserialize<'de> for Regex {
    #[inline(always)]
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pattern = String::deserialize(deserializer)?;
        Self::new(&pattern).map_err(serde::de::Error::custom)
    }
}

pub(crate) fn escape(pattern: &'_ str) -> Cow<'_, str> {
    fancy_regex::escape(pattern)
}
