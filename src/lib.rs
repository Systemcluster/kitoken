//! **Tokenizer for language models.**
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use kitoken::Kitoken;
//! let encoder = Kitoken::from_file("tests/models/llama2.kit")?;
//!
//! let tokens = encoder.encode("Your future belongs to me.", true)?;
//! let string = String::from_utf8(encoder.decode(&tokens, true)?)?;
//!
//! assert!(string == "Your future belongs to me.");
//! # Ok(())
//! # }
//! ```
//!
//! # Overview
//!
//! Kitoken is a fast and versatile tokenizer for language models with support for BPE, Unigram and WordPiece tokenization.
//!
//! Kitoken is compatible with many existing tokenizer formats,
//! including [SentencePiece](https://github.com/google/sentencepiece), [HuggingFace Tokenizers](https://github.com/huggingface/tokenizers), [OpenAI Tiktoken](https://github.com/openai/tiktoken) and [Mistral Tekken](https://docs.mistral.ai/guides/tokenization/),
//! and provides utilities for converting these formats. See [`convert`] for information about supported the formats and conversion utilities.
//!
//! See [`Kitoken`] for the main entry point and additional information.
//!
//! # Cargo features
//!
//! ### Default features
//!
//! - `std`: Enables standard library features, including reading and writing definitions from and to files.
//! - `serialization`: Enables `serde` implementations and methods for serialization and deserialization of definitions.
//! - `normalization`: Enables all input normalization features. When disabled, individual normalizers can be enabled using the following features:
//!   - `normalization-unicode`: Enables unicode input normalization support. This is required for certain models.
//!     Can be disabled to reduce binary size if unicode normalization is not required.
//!   - `normalization-charsmap`: Enables precompiled charsmap input normalization support. This is required for certain models.
//!     Can be disabled to reduce binary size if charsmap normalization is not required.
//! - `convert`: Enables detection and conversion utilities for common tokenizer data formats. When disabled, individual converters can be enabled using the following features:
//!   - `convert-tokenizers`: Enables conversion from HuggingFace Tokenizers tokenizer definitions.
//!   - `convert-sentencepiece`: Enables conversion from SentencePiece tokenizer definitions.
//!   - `convert-tiktoken`: Enables conversion from OpenAI Tiktoken tokenizer definitions.
//!   - `convert-tekken`: Enables conversion from Mistral Tekken tokenizer definitions.
//!   - `convert-detect`: Enables detection of supported formats during deserialization. Enables the serialization feature.
//! - `regex-perf`: Enables additional regex performance optimizations. Can be disabled to reduce binary size.
//! - `multiversion`: Enables the use of multiversion for generating multiple code paths with different CPU feature utilization.
//!
//! ### Optional features
//!
//! - `split`: Enables additional split features including unicode script splitting.
//!   - `split-unicode-script`: Enables unicode script splitting. This is required for certain models.
//!     Disabled by default since it increases binary size and the majority of models don't require it.
//! - `regex-unicode`: Enables support for additional regex unicode patterns including script and segmentation extensions.
//!   Disabled by default since it increases binary size and the majority of models don't make use of these patterns.
//! - `web`: Enables fetching definitions from HuggingFace or other URLs.

#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(docsrs, doc(auto_cfg))]

extern crate alloc;

#[cfg(feature = "std")]
extern crate std;

mod bytemap;
mod cache;
mod charsmap;
mod config;
mod decoder;
mod definition;
mod encoder;
mod regex;
mod vocab;

#[cfg(feature = "serialization")]
mod serialization;
#[cfg(feature = "web")]
mod web;

pub mod convert;

use alloc::boxed::Box;
use alloc::fmt::Debug;
use alloc::string::String;
use alloc::vec::Vec;
use core::str::Utf8Error;

use derive_more::{Deref, DerefMut};
use hashbrown::HashMap;

use crate::cache::Cache;

pub use crate::charsmap::*;
pub use crate::config::*;
pub use crate::decoder::*;
pub use crate::definition::*;
pub use crate::encoder::*;
pub use crate::regex::*;
pub use crate::vocab::*;

#[cfg(feature = "serialization")]
pub use crate::serialization::*;
#[cfg(feature = "web")]
pub use crate::web::*;

#[doc(hidden)]
pub mod util;

/// Errors encountered during initialization.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum InitializationError {
    /// The configuration failed to validate.
    #[error("invalid config: {0}")]
    InvalidConfig(ConfigurationError),
    /// The encoder and scores must have the same length in unigram mode.
    #[error(
        "encoder and scores must have the same length in unigram mode and every token must have a score"
    )]
    InvalidScores,
    /// The encoder and decoder must have the same length and the encoder must not have duplicates.
    #[error("encoder and decoder must have the same length and vocab must not have duplicates")]
    InvalidEncoder,
    /// The special encoder and decoder must have the same length and the special encoder must not have duplicates.
    #[error(
        "special encoder and decoder must have the same length and specials must not have duplicates"
    )]
    InvalidSpecialEncoder,
    /// The split regex failed to compile.
    #[error("invalid regex: {0}")]
    InvalidRegex(String),
    /// The special encoder must contain valid utf-8.
    #[error("invalid utf-8: {0}")]
    InvalidUtf8(Utf8Error),
}
impl From<ConfigurationError> for InitializationError {
    #[inline(always)]
    fn from(e: ConfigurationError) -> Self {
        Self::InvalidConfig(e)
    }
}
impl From<RegexError> for InitializationError {
    #[inline(always)]
    fn from(e: RegexError) -> Self {
        Self::InvalidRegex(e.0)
    }
}
impl From<Utf8Error> for InitializationError {
    #[inline(always)]
    fn from(e: Utf8Error) -> Self {
        Self::InvalidUtf8(e)
    }
}

#[derive(Clone, Deref, DerefMut)]
struct SpecialsMap(HashMap<TokenBytes, SpecialToken>);
impl FromIterator<(TokenBytes, SpecialToken)> for SpecialsMap {
    #[inline(always)]
    fn from_iter<I: IntoIterator<Item = (TokenBytes, SpecialToken)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}
impl Debug for SpecialsMap {
    #[inline(never)]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.0.values()).finish()
    }
}

/// Special token specification for encoding and decoding.
pub trait SpecialTokenKinds {
    fn as_kinds(&self, meta: &Metadata) -> &[SpecialTokenKind];
}
/// Includes all [`SpecialTokenKind`] when `true`, [`SpecialTokenKind::Priority`] when `false` for "tokenizers" metadata, [`SpecialTokenKind::Priority`] and [`SpecialTokenKind::Unknown`] when `false` otherwise.
impl SpecialTokenKinds for bool {
    #[inline(always)]
    fn as_kinds(&self, meta: &Metadata) -> &[SpecialTokenKind] {
        if *self {
            &[
                SpecialTokenKind::Control,
                SpecialTokenKind::Priority,
                SpecialTokenKind::Unknown,
            ]
        } else if meta.source == "tokenizers" {
            &[SpecialTokenKind::Priority]
        } else {
            &[SpecialTokenKind::Priority, SpecialTokenKind::Unknown]
        }
    }
}
impl<'a> SpecialTokenKinds for &'a [SpecialTokenKind] {
    #[inline(always)]
    fn as_kinds(&self, _meta: &Metadata) -> &'a [SpecialTokenKind] {
        self
    }
}
impl SpecialTokenKinds for Vec<SpecialTokenKind> {
    #[inline(always)]
    fn as_kinds(&self, _meta: &Metadata) -> &[SpecialTokenKind] {
        self
    }
}

/// Kitoken tokenizer.
/// A fast and versatile tokenizer for language models.
#[derive(Debug)]
pub struct Kitoken {
    encoder: Box<dyn Encoder>,
    decoder: Decoder,

    specials: SpecialsMap,

    extract_split: Regex,
    special_split: Regex,

    config: Configuration,
    meta:   Metadata,

    cache: Option<Cache>,
}
impl Kitoken {
    /// Default maximum number of cached parts.
    pub const DEFAULT_CACHE_CAPACITY: usize = 1024;

    /// Creates a tokenizer from the given encoder, specials, scores and config.
    ///
    /// Returns an error if the config is invalid, the special encoder contains invalid utf-8, the encoder or special encoder contain duplicates,
    /// or the encoder and scores have different lengths in unigram mode.
    #[inline(never)]
    pub fn new(
        model: Model, specials: SpecialVocab, config: Configuration, meta: Metadata,
    ) -> Result<Self, InitializationError> {
        if let Err(error) = config.validate() {
            return Err(InitializationError::InvalidConfig(error));
        }

        let special_split = Regex::new(
            &specials
                .iter()
                .filter(|special| !special.extract)
                .map(|special| core::str::from_utf8(&special.bytes))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|s| regex::escape(s))
                .collect::<Vec<_>>()
                .join("|"),
        )?;
        let extract_split = Regex::new(
            &specials
                .iter()
                .filter(|special| special.extract)
                .map(|special| core::str::from_utf8(&special.bytes))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|s| regex::escape(s))
                .collect::<Vec<_>>()
                .join("|"),
        )?;

        let (encoder, decoder) = match model {
            Model::BytePair { vocab, chars } => {
                let decoder = Decoder::new(&vocab, &specials, &config);
                let encoder = Box::new(BytePair::new(vocab, &specials, &config, chars)?) as _;
                (encoder, decoder)
            }
            Model::Unigram { vocab, scores } => {
                let decoder = Decoder::new(&vocab, &specials, &config);
                let encoder = Box::new(Unigram::new(vocab, &specials, &config, scores)?) as _;
                (encoder, decoder)
            }
            Model::WordPiece {
                vocab,
                max_word_chars,
            } => {
                let decoder = Decoder::new(&vocab, &specials, &config);
                let encoder =
                    Box::new(WordPiece::new(vocab, &specials, &config, max_word_chars)) as _;
                (encoder, decoder)
            }
        };

        let specials_len = specials.len();
        let specials = specials
            .into_iter()
            .map(|special| (special.bytes.clone(), special))
            .collect::<SpecialsMap>();
        if specials_len != specials.len() {
            return Err(InitializationError::InvalidSpecialEncoder);
        }

        Ok(Self {
            encoder,
            decoder,
            specials,
            special_split,
            extract_split,
            config,
            meta,
            cache: Cache::new(Self::DEFAULT_CACHE_CAPACITY),
        })
    }

    /// Sets the maximum number of cached parts, `0` disables the cache.
    ///
    /// Parts are the segments of the input text separated by extracted special tokens.
    /// Defaults to [`Self::DEFAULT_CACHE_CAPACITY`].
    #[inline(never)]
    pub fn with_cache_capacity(mut self, capacity: usize) -> Self {
        self.cache = Cache::new(capacity);
        self
    }

    /// Encodes the given text into a sequence of tokens.
    ///
    /// `encode_specials` specifies which special tokens are tokenized with the special vocabulary instead of the regular vocabulary.
    ///
    /// Returns a list of tokens, or an error if no token for a part exists in the encoder, and the configuration has no unknown token or skip fallback set.
    #[inline(always)]
    pub fn encode(
        &self, text: impl AsRef<str>, encode_specials: impl SpecialTokenKinds,
    ) -> Result<Vec<TokenId>, EncodeError> {
        self.inner_encode(text, encode_specials.as_kinds(&self.meta))
    }

    #[inline(never)]
    fn inner_encode(
        &self, text: impl AsRef<str>, encode_specials: &[SpecialTokenKind],
    ) -> Result<Vec<TokenId>, EncodeError> {
        let text = text.as_ref();
        let mut extracted = if self.extract_split.is_empty() {
            Vec::with_capacity(0)
        } else {
            let mut extracted = self.extract_split.find_iter(text);
            extracted.reverse();
            extracted
        };
        let mut parts = Vec::with_capacity(extracted.len() * 2 + 1);
        let mut posit = 0;
        while posit < text.len() {
            if let Some(next) = extracted.pop() {
                if next.0 > posit {
                    parts.push(TextPart::new(&text[posit..next.0], Token::INVALID));
                }
                let special = &self.specials[&text.as_bytes()[next.0..next.1]];
                if encode_specials.contains(&special.kind) {
                    parts.push(TextPart::new(&text[next.0..next.1], special.id));
                } else {
                    parts.push(TextPart::new(&text[next.0..next.1], Token::INVALID));
                }
                posit = next.1;
            } else {
                parts.push(TextPart::new(&text[posit..], Token::INVALID));
                posit = text.len();
            }
        }
        // Normalization depends on the position of the part and splitting on the encoded special kinds.
        let kinds = encode_specials.iter().fold(0, |kinds, kind| kinds | 1 << *kind as u8);
        let mut misses = Vec::new();
        let mut end = 0;
        for (i, part) in parts.iter_mut().enumerate() {
            let start = end;
            end += part.text.len();
            if part.special != Token::INVALID {
                continue;
            }
            if let Some(cache) = &self.cache {
                let context = kinds | ((start == 0) as u8) << 3 | ((end == text.len()) as u8) << 4;
                part.cached = cache.get(&part.text, context);
                if part.cached.is_some() {
                    continue;
                }
                misses.push((i, &text[start..end], context));
            }
            let position_end = if end == text.len() { usize::MAX } else { end };
            self.config.normalize(&mut part.text, start..position_end);
        }
        let mut bounds = Vec::with_capacity(parts.len() + 1);
        let mut parts = parts.iter().fold(Vec::with_capacity(text.len() / 6), |mut acc, part| {
            bounds.push(acc.len());
            let mut specials = if part.special != Token::INVALID || part.cached.is_some() {
                acc.push(part.clone());
                return acc;
            } else if self.special_split.is_empty() {
                Vec::with_capacity(0)
            } else {
                let mut specials = self
                    .special_split
                    .find_iter(&part.text)
                    .into_iter()
                    .map(|(start, end)| {
                        (start, end, &self.specials[part.text[start..end].as_bytes()])
                    })
                    .filter(|(_, _, special)| encode_specials.contains(&special.kind))
                    .collect::<Vec<_>>();
                specials.reverse();
                specials
            };
            let mut posit = 0;
            while posit < part.text.len() {
                if let Some(next) = specials.pop() {
                    if next.0 > posit {
                        for (start, end) in self.config.split(&part.text[posit..next.0]) {
                            if end > start {
                                acc.push(TextPart::new(
                                    &part.text[posit + start..posit + end],
                                    Token::INVALID,
                                ));
                            }
                        }
                    }
                    acc.push(TextPart::new(&part.text[next.0..next.1], next.2.id));
                    posit = next.1;
                } else {
                    for (start, end) in self.config.split(&part.text[posit..part.text.len()]) {
                        if end > start {
                            acc.push(TextPart::new(
                                &part.text[posit + start..posit + end],
                                Token::INVALID,
                            ));
                        }
                    }
                    posit = part.text.len();
                }
            }
            acc
        });
        bounds.push(parts.len());
        let mut result = self.encoder.encode(text, &mut parts)?;
        if let Some(cache) = &self.cache {
            let offset = |i: usize| parts.get(i).map_or(result.len(), |part| part.offset);
            for (i, raw, context) in misses {
                cache.insert(raw, context, &result[offset(bounds[i])..offset(bounds[i + 1])]);
            }
        }
        self.config.process(&mut result);
        Ok(result)
    }

    /// Decodes the given sequence of tokens into text.
    ///
    /// `decode_specials` specifies which tokens from the special vocabulary are included in the output.
    ///
    /// Returns a list of bytes, or an error if no byte sequence for a token exists.
    #[inline(never)]
    pub fn decode(
        &self, tokens: impl AsRef<[TokenId]>, decode_specials: impl SpecialTokenKinds,
    ) -> Result<Vec<u8>, DecodeError> {
        let tokens = tokens.as_ref();
        let mut result = self.decoder.decode(tokens, decode_specials.as_kinds(&self.meta))?;
        self.config.decode(&mut result);
        Ok(result)
    }

    /// Returns the configuration.
    #[inline(always)]
    pub fn config(&self) -> &Configuration {
        &self.config
    }

    /// Returns the metadata.
    #[inline(always)]
    pub fn meta(&self) -> &Metadata {
        &self.meta
    }
}
