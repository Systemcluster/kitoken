//! Encoder for the tokenizer.

use alloc::borrow::Cow;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Debug;

use crate::{Kitoken, Model, SpecialTokenKind, Token, TokenId};

mod bytepair;
mod unigram;
mod wordpiece;

pub(crate) use bytepair::*;
pub(crate) use unigram::*;
pub(crate) use wordpiece::*;

/// Errors encountered during encoding.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    /// A piece could not be encoded.
    #[error("invalid piece {0:?}")]
    InvalidPiece(Vec<u8>),
}

/// Part of a text.
#[derive(Debug)]
pub(crate) struct TextPart<'a> {
    pub text:    Cow<'a, str>,
    pub special: TokenId,
    /// Cached tokens, emitted by the encoder instead of encoding the text.
    pub cached:  Option<Arc<[TokenId]>>,
    /// Index of the first token of this part in the encoded result, set by the encoder.
    pub offset:  usize,
}
impl<'a> TextPart<'a> {
    #[inline(always)]
    pub(crate) fn new(text: impl Into<Cow<'a, str>>, special: TokenId) -> Self {
        Self {
            text: text.into(),
            special,
            cached: None,
            offset: 0,
        }
    }
}
pub(crate) struct EncodeInput<'a, 'text> {
    pub tokenizer:       &'a Kitoken,
    pub parts:           &'a mut [TextPart<'text>],
    pub encode_specials: &'a [SpecialTokenKind],
    pub len:             usize,
}
impl<'a> EncodeInput<'a, '_> {
    /// Only raw parts need cache offsets. Split pieces borrow the normalized text directly.
    #[inline(always)]
    fn encode(
        self, min: usize, max: usize,
        mut encode: impl FnMut(&'a str, &mut Vec<TokenId>) -> Result<(), EncodeError>,
    ) -> Result<Vec<TokenId>, EncodeError> {
        let mut result = Vec::with_capacity(self.len / min + max);
        let tokenizer = self.tokenizer;
        let mut split = |text: &'a str, result: &mut Vec<TokenId>| {
            tokenizer.config.for_each_piece(text, |s| encode(s, result))
        };
        for part in self.parts {
            part.offset = result.len();
            if part.special != Token::INVALID {
                result.push(part.special);
                continue;
            }
            if let Some(cached) = &part.cached {
                result.extend_from_slice(cached);
                continue;
            }
            let text = part.text.as_ref();
            let mut pos = 0;
            if !tokenizer.special_split.is_empty() {
                for (start, end) in tokenizer.special_split.find_iter(text) {
                    let special = &tokenizer.specials[&text.as_bytes()[start..end]];
                    if self.encode_specials.contains(&special.kind) {
                        split(&text[pos..start], &mut result)?;
                        result.push(special.id);
                        pos = end;
                    }
                }
            }
            split(&text[pos..], &mut result)?;
        }
        Ok(result)
    }
}

/// Encoder for the tokenizer.
pub(crate) trait Encoder: Debug + Send + Sync + 'static {
    /// Encodes the given parts into a sequence of tokens.
    ///
    /// Returns an error if no token for a part exists in the encoder, and the configuration has no unknown token or skip fallback set.
    fn encode(&self, input: EncodeInput) -> Result<Vec<TokenId>, EncodeError>;

    /// Returns the vocabulary and scores.
    fn model(&self) -> Model;
}
