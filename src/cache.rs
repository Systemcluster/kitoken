//! Cache for encoded parts.

use alloc::string::String;
use alloc::sync::Arc;
use core::fmt::Debug;

use hashbrown::HashMap;
use spin::Mutex;

use crate::TokenId;

/// Cache mapping raw parts to their encoded tokens.
/// The context distinguishes encodings of the same text that depend on its position or the encoded special tokens.
pub(crate) struct Cache {
    pub capacity: usize,
    parts:        Mutex<HashMap<String, (u8, Arc<[TokenId]>)>>,
}
impl Cache {
    #[inline(never)]
    pub fn new(capacity: usize) -> Option<Self> {
        (capacity > 0).then(|| Self {
            capacity,
            parts: Mutex::new(HashMap::new()),
        })
    }

    #[inline(always)]
    pub fn get(&self, text: &str, context: u8) -> Option<Arc<[TokenId]>> {
        let parts = self.parts.lock();
        let (cached, tokens) = parts.get(text)?;
        (*cached == context).then(|| tokens.clone())
    }

    #[inline(never)]
    pub fn insert(&self, text: &str, context: u8, tokens: &[TokenId]) {
        let mut parts = self.parts.lock();
        if parts.len() >= self.capacity {
            parts.clear();
        }
        parts.insert(text.into(), (context, tokens.into()));
    }
}
impl Debug for Cache {
    #[inline(never)]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Cache").field("capacity", &self.capacity).finish()
    }
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;
    use alloc::vec;

    use crate::*;

    #[test]
    fn cached_parts_encode_like_uncached_parts() {
        let special = |id, byte, kind, extract| SpecialToken {
            id,
            bytes: vec![byte],
            kind,
            extract,
            ident: None,
            score: 0.0,
        };
        let conditional = |condition, normalization| Normalization::Conditional {
            condition,
            normalization: Box::new(normalization),
        };
        let tokenizer = |capacity| {
            let vocab = b"ab^$s|".iter().enumerate();
            Kitoken::new(
                Model::BytePair {
                    vocab: vocab.map(|(id, &byte)| (id as TokenId, vec![byte]).into()).collect(),
                    chars: false,
                },
                vec![
                    special(10, b'|', SpecialTokenKind::Priority, true),
                    special(11, b's', SpecialTokenKind::Control, false),
                ],
                Configuration {
                    normalization: vec![
                        conditional(NormalizationCondition::StartOfText, Normalization::Prepend {
                            prepend: "^".into(),
                        }),
                        conditional(NormalizationCondition::EndOfText, Normalization::Append {
                            append: "$".into(),
                        }),
                    ],
                    ..Default::default()
                },
                Default::default(),
            )
            .unwrap()
            .with_cache_capacity(capacity)
        };
        let (cached, uncached) = (tokenizer(4), tokenizer(0));
        for _ in 0..2 {
            for text in ["as|as|as", "as", "as|", "|as", "b|as|b|as"] {
                for specials in [true, false] {
                    let expected = uncached.encode(text, specials).unwrap();
                    assert_eq!(cached.encode(text, specials).unwrap(), expected);
                }
            }
        }
    }
}
