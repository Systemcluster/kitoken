//! Utilities for converting different tokenizer formats into Kitoken definitions.
//!
//! Additional methods for initializing from supported formats are also available in [`Definition`](crate::Definition) and [`Kitoken`](crate::Kitoken).

use alloc::string::String;

use crate::{InitializationError, RegexError};

#[cfg(feature = "convert-sentencepiece")]
mod sentencepiece;
#[cfg(feature = "convert-sentencepiece")]
pub use sentencepiece::*;

#[cfg(feature = "convert-tiktoken")]
mod tiktoken;
#[cfg(feature = "convert-tiktoken")]
pub use tiktoken::*;

#[cfg(feature = "convert-tokenizers")]
mod tokenizers;
#[cfg(feature = "convert-tokenizers")]
pub use tokenizers::*;

#[cfg(feature = "convert-tekken")]
mod tekken;
#[cfg(feature = "convert-tekken")]
pub use tekken::*;

/// Errors encountered when the conversion fails.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum ConversionError {
    /// The data is invalid. See the error message for more information.
    #[error("invalid data: {0}")]
    InvalidData(String),
    /// The configuration is not supported.
    #[error("unsupported configuration: {0}")]
    UnsupportedConfiguration(String),
    /// A regex failed to compile.
    #[error("invalid regex: {0}")]
    InvalidRegex(String),
    /// The tokenizer failed to initialize.
    #[error("{0}")]
    InitializationError(InitializationError),
    /// Reading the data failed.
    #[cfg(feature = "std")]
    #[error("{0}")]
    IOError(#[from] std::io::Error),
}
impl From<InitializationError> for ConversionError {
    fn from(e: InitializationError) -> Self {
        Self::InitializationError(e)
    }
}
impl From<RegexError> for ConversionError {
    fn from(e: RegexError) -> Self {
        Self::InvalidRegex(e.0)
    }
}

/// Split only at metaspace boundaries that no vocabulary piece can cross.
#[cfg(any(feature = "convert-sentencepiece", feature = "convert-tokenizers"))]
fn bpe_metaspace_split<'a>(
    vocab: impl Iterator<Item = &'a [u8]>, suffix: bool,
) -> Result<Option<crate::Split>, RegexError> {
    use crate::{Regex, Split, SplitBehavior};
    use alloc::format;
    use alloc::vec::Vec;
    use bstr::ByteSlice;

    let space = "\u{2581}".as_bytes();
    let mut continuations = Vec::new();
    for text in vocab {
        for i in text.find_iter(space) {
            if suffix {
                if text.len() > i + space.len() && !text[i + space.len()..].starts_with(space) {
                    return Ok(None);
                }
            } else if i > 0 && !text[..i].ends_with(space) {
                let Ok(continuation) = core::str::from_utf8(&text[i..]) else {
                    return Ok(None);
                };
                continuations.push(continuation);
            }
        }
    }
    continuations.sort_unstable();
    continuations.dedup();
    if continuations.len() > 64 {
        return Ok(None);
    }
    let (pattern, behavior) = if continuations.is_empty() {
        (
            Regex::new("\u{2581}+")?.into(),
            if suffix {
                SplitBehavior::MergeLeft
            } else {
                SplitBehavior::MergeRight
            },
        )
    } else {
        let continuations = continuations
            .iter()
            .map(|text| {
                let rest = text.trim_start_matches('\u{2581}');
                let spaces = (text.len() - rest.len()) / space.len();
                if rest.is_empty() {
                    format!("|\u{2581}{{{spaces},}}")
                } else {
                    format!("|\u{2581}{{{spaces}}}{}", crate::regex::escape(rest))
                }
            })
            .collect::<String>();
        (
            Regex::new(&format!("\u{2581}*(?:[^\u{2581}]{continuations})+|\u{2581}+"))?.into(),
            SplitBehavior::Match,
        )
    };
    Ok(Some(Split::Pattern { pattern, behavior }))
}
