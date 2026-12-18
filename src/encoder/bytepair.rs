//! BytePair and CharPair encoder.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::fmt::Debug;
use core::sync::atomic::{AtomicU8, Ordering as AtomicOrdering};

use hashbrown::HashMap;
use orx_priority_queue::{DaryHeapOfIndices, PriorityQueue, PriorityQueueDecKey};

use crate::bytemap::ByteMap;
use crate::{
    Configuration, EncodeError, EncodeInput, Encoder, Fallback, InitializationError,
    InsertionPosition, Model, SpecialToken, SpecialTokenKind, SpecialVocab, TokenId, Vocab,
};

type TokenRank = u32;

#[derive(Debug, Clone, Copy)]
#[repr(C)]
struct RankedPart {
    pub start: u32,
    pub rank:  TokenRank,
}
impl RankedPart {
    fn new(start: usize) -> Self {
        Self {
            start: start as u32,
            rank:  TokenRank::MAX,
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[repr(C)]
struct PartState {
    start: u32,
    width: u32,
    prior: u32,
    after: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C)]
struct MergePriority {
    rank:  TokenRank,
    index: u32,
}

type PieceHeap = DaryHeapOfIndices<u32, MergePriority, 4>;

#[derive(Clone, Copy)]
struct RankedToken {
    rank: TokenRank,
    id:   TokenId,
}

impl RankedToken {
    const MISSING: Self = Self {
        rank: TokenRank::MAX,
        id:   0,
    };
}

#[derive(Clone, Copy)]
struct Triple {
    token:    RankedToken,
    premerge: TokenRank,
}

#[inline(always)]
fn pair(a: u8, b: u8) -> usize {
    usize::from(u16::from_be_bytes([a, b]))
}

#[inline(always)]
fn triple(a: u8, b: u8, c: u8) -> Option<usize> {
    if a & 0xf0 == 0xe0 && b & 0xc0 == 0x80 && c & 0xc0 == 0x80 {
        Some((usize::from(a & 15) << 12) | (usize::from(b & 63) << 6) | usize::from(c & 63))
    } else {
        None
    }
}

#[derive(Clone)]
struct Vocabulary {
    map:     ByteMap<RankedToken>,
    pairs:   Box<[RankedToken]>,
    triples: Box<[Triple]>,
    edges:   Box<[TokenRank]>,
}
impl Vocabulary {
    fn new(vocab: Vocab, premerge: bool) -> Result<Self, InitializationError> {
        let len = vocab.len();
        let mut pairs = vec![RankedToken::MISSING; 65536].into_boxed_slice();
        let mut triples = Vec::new();
        for (rank, token) in vocab.iter().enumerate() {
            let entry = RankedToken {
                rank: rank as TokenRank,
                id:   token.id,
            };
            match token.bytes[..] {
                [a, b] => pairs[pair(a, b)] = entry,
                [a, b, c] => {
                    let Some(i) = triple(a, b, c) else { continue };
                    if triples.is_empty() {
                        triples.resize(65536, Triple {
                            token:    RankedToken::MISSING,
                            premerge: TokenRank::MAX,
                        });
                    }
                    // Only previously seen pairs are known to precede the triple.
                    let first = pairs[pair(a, b)].rank.min(pairs[pair(b, c)].rank);
                    triples[i] = Triple {
                        token:    entry,
                        premerge: if first < entry.rank {
                            entry.rank
                        } else {
                            TokenRank::MAX
                        },
                    };
                }
                _ => {}
            }
        }
        let mut edges = vec![TokenRank::MAX; if premerge { 65536 } else { 0 }].into_boxed_slice();
        let map = vocab
            .into_iter()
            .enumerate()
            .map(|(rank, token)| {
                let rank = rank as TokenRank;
                if premerge {
                    let bytes = &token.bytes;
                    // A merge touching one or two bytes of a block must cross one of
                    // the first or last two boundaries of a vocabulary token.
                    for window in bytes.windows(2).take(2).chain(bytes.windows(2).rev().take(2)) {
                        let edge = &mut edges[pair(window[0], window[1])];
                        *edge = (*edge).min(rank);
                    }
                    // An early merge must not expose a higher-priority extension either.
                    if bytes.len() > 3 {
                        for s in [&bytes[..3], &bytes[bytes.len() - 3..]] {
                            if let Some(i) = triple(s[0], s[1], s[2])
                                && let Some(entry) = triples.get_mut(i)
                                && rank < entry.premerge
                            {
                                entry.premerge = TokenRank::MAX;
                            }
                        }
                    }
                }
                (token.bytes, RankedToken { rank, id: token.id })
            })
            .collect::<ByteMap<_>>();
        if len != map.len() {
            return Err(InitializationError::InvalidEncoder);
        }
        Ok(Self {
            map,
            pairs,
            triples: triples.into_boxed_slice(),
            edges,
        })
    }

    #[inline(always)]
    fn get(&self, bytes: &[u8]) -> Option<RankedToken> {
        let token = if let [a, b] = bytes {
            self.pairs[pair(*a, *b)]
        } else if let [a, b, c] = bytes
            && let Some(i) = triple(*a, *b, *c)
        {
            self.triples.get(i)?.token
        } else {
            return self.map.get(bytes).copied();
        };
        (token.rank != TokenRank::MAX).then_some(token)
    }

    /// Collapse only blocks whose internal merges precede every possible
    /// overlapping merge. Independent merges commute, even for nonmonotone ranks.
    fn initial_bytes(&self, bytes: &[u8], parts: &mut Vec<RankedPart>) {
        let edge = |i: usize| {
            if i == 0 || i == bytes.len() {
                TokenRank::MAX
            } else {
                self.edges[pair(bytes[i - 1], bytes[i])]
            }
        };
        let mut i = 0;
        while i < bytes.len() {
            parts.push(RankedPart::new(i));
            let rest = &bytes[i..];
            i += if let [a, b, c, ..] = rest
                && let Some(t) = triple(*a, *b, *c)
                && let Some(entry) = self.triples.get(t)
                && entry.premerge < edge(i).min(edge(i + 3))
            {
                3
            } else if let [a, b, ..] = rest
                && self.pairs[pair(*a, *b)].rank < edge(i).min(edge(i + 2))
            {
                2
            } else {
                1
            };
        }
    }
}

/// Token reachability list.
/// Stores whether tokens are produced by merging their own characters.
struct ReachableMap(Box<[AtomicU8]>);
impl ReachableMap {
    const NO: u8 = 2;
    const UNKNOWN: u8 = 0;
    const YES: u8 = 1;

    fn new(len: usize) -> Self {
        Self((0..len).map(|_| AtomicU8::new(Self::UNKNOWN)).collect())
    }

    #[inline(always)]
    fn get(&self, token: TokenId) -> u8 {
        self.0.get(token as usize).map_or(Self::NO, |s| s.load(AtomicOrdering::Relaxed))
    }

    #[inline(always)]
    fn set(&self, token: TokenId, value: bool) {
        if let Some(s) = self.0.get(token as usize) {
            s.store(if value { Self::YES } else { Self::NO }, AtomicOrdering::Relaxed);
        }
    }
}
impl Clone for ReachableMap {
    fn clone(&self) -> Self {
        Self(self.0.iter().map(|s| AtomicU8::new(s.load(AtomicOrdering::Relaxed))).collect())
    }
}

/// BytePair and CharPair encoder.
#[derive(Clone)]
pub(crate) struct BytePair {
    vocab: Vocabulary,
    cache: ReachableMap,

    unknown:     Option<SpecialToken>,
    end_of_word: Option<String>,
    chars:       bool,
    fallback:    Vec<Fallback>,

    max_token_bytes: usize,
    min_token_bytes: usize,
}
impl Debug for BytePair {
    #[inline(never)]
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.debug_struct("BytePair")
            .field("vocab", &format!("Vocabulary({})", self.vocab.map.len()))
            .field("cache", &format!("Cache({})", self.cache.0.len()))
            .field("unknown", &self.unknown)
            .field("end_of_word", &self.end_of_word)
            .field("chars", &self.chars)
            .field("fallback", &self.fallback)
            .field("max_token_bytes", &self.max_token_bytes)
            .field("min_token_bytes", &self.min_token_bytes)
            .finish()
    }
}
impl Encoder for BytePair {
    #[inline(always)]
    fn encode(&self, input: EncodeInput) -> Result<Vec<TokenId>, EncodeError> {
        if self.chars {
            self.encode_parts::<true>(input)
        } else {
            self.encode_parts::<false>(input)
        }
    }

    #[inline(always)]
    fn model(&self) -> Model {
        let mut vocab = self.vocab.map.iter().collect::<Vec<_>>();
        vocab.sort_unstable_by_key(|(_, token)| token.rank);
        let vocab = vocab.into_iter().map(|(k, v)| (v.id, k).into()).collect();
        let chars = self.chars;
        Model::BytePair { vocab, chars }
    }
}
impl BytePair {
    const CACHE_MAX_BYTES: usize = 64;
    const CACHE_MAX_PIECES: usize = 8192;
    const ENCODE_LINEAR_BYTE_LIMIT: usize = 192;
    const ENCODE_LINEAR_CHAR_LIMIT: usize = 32;

    #[inline(never)]
    pub fn new(
        vocab: Vocab, specials: &SpecialVocab, config: &Configuration, chars: bool,
    ) -> Result<Self, InitializationError> {
        let unknown = specials
            .iter()
            .find(|special| special.kind == SpecialTokenKind::Unknown)
            .cloned();
        let end_of_word = config.templates.iter().find_map(|template| {
            if template.position == InsertionPosition::WordEnd {
                Some(template.content.clone())
            } else {
                None
            }
        });

        let max_token_bytes = vocab.iter().map(|t| t.bytes.len()).max().unwrap().max(1);
        let min_token_bytes = vocab.iter().map(|t| t.bytes.len()).min().unwrap().max(1);
        let fallback = config.fallback.clone();

        let cache = ReachableMap::new(if chars {
            vocab.iter().map(|t| t.id as usize + 1).max().unwrap_or(0)
        } else {
            0
        });
        Ok(Self {
            vocab: Vocabulary::new(vocab, !chars && end_of_word.is_none())?,
            cache,
            unknown,
            end_of_word,
            chars,
            fallback,
            max_token_bytes,
            min_token_bytes,
        })
    }
}
impl BytePair {
    #[inline(never)]
    fn encode_parts<const CHARS: bool>(
        &self, input: EncodeInput,
    ) -> Result<Vec<TokenId>, EncodeError> {
        let mut buffer = Vec::new();
        let mut heap = PieceHeap::with_index_bound(0);
        let mut state = Vec::new();
        let mut pieces = HashMap::<&str, (usize, usize)>::new();
        let mut word = String::new();
        input.encode(self.min_token_bytes, self.max_token_bytes, |part, result| {
            let bytes = if let Some(suffix) = &self.end_of_word {
                word.clear();
                word.push_str(part);
                word.push_str(suffix);
                word.as_bytes()
            } else {
                part.as_bytes()
            };
            let mut check = None;
            if bytes.len() <= self.max_token_bytes
                && bytes.len() >= self.min_token_bytes
                && let Some(token) = self.vocab.get(bytes)
            {
                let reachable = if CHARS {
                    self.cache.get(token.id)
                } else {
                    ReachableMap::YES
                };
                if reachable == ReachableMap::YES
                    || reachable == ReachableMap::UNKNOWN && part.chars().nth(2).is_none()
                {
                    result.push(token.id);
                    return Ok(());
                }
                if reachable == ReachableMap::UNKNOWN {
                    check = Some(token.id);
                }
            }
            if bytes.len() <= Self::CACHE_MAX_BYTES
                && let Some(&(start, end)) = pieces.get(part)
            {
                result.extend_from_within(start..end);
                return Ok(());
            }
            let start = result.len();
            buffer.clear();
            let long = if CHARS {
                part.len() > Self::ENCODE_LINEAR_CHAR_LIMIT
                    && part.chars().nth(Self::ENCODE_LINEAR_CHAR_LIMIT).is_some()
            } else {
                part.len() > Self::ENCODE_LINEAR_BYTE_LIMIT
            };
            if long {
                self.encode_pairs_heap::<CHARS>(
                    part,
                    bytes,
                    &mut buffer,
                    &mut heap,
                    &mut state,
                    result,
                )?;
            } else {
                if CHARS {
                    buffer.extend(part.char_indices().map(|(i, _)| RankedPart::new(i)));
                } else if bytes.len() >= 6 && !self.vocab.edges.is_empty() && !bytes.is_ascii() {
                    self.vocab.initial_bytes(bytes, &mut buffer);
                } else {
                    buffer.extend((0..part.len()).map(RankedPart::new));
                }
                self.encode_pairs(bytes, &mut buffer, result, 0, &self.fallback)?;
            }
            if let Some(token) = check {
                self.cache.set(token, result[start..] == [token]);
            }
            if bytes.len() <= Self::CACHE_MAX_BYTES && pieces.len() < Self::CACHE_MAX_PIECES {
                pieces.insert(part, (start, result.len()));
            }
            Ok(())
        })
    }
}
impl BytePair {
    /// Encodes the given piece into a sequence of tokens using the BPE algorithm.
    ///
    /// Returns an error if no token for a part exists in the encoder, no unknown token id is set in the configuration, and no fallback is set.
    #[inline(never)]
    fn encode_pairs(
        &self, piece: &[u8], buffer: &mut Vec<RankedPart>, result: &mut Vec<TokenId>, start: usize,
        fallback: &[Fallback],
    ) -> Result<(), EncodeError> {
        buffer.push(RankedPart::new(piece.len()));
        BytePair::merge_bpe_parts(piece, buffer, start, &self.vocab);
        let end = buffer.len() - 1;
        for i in start..end {
            let piece = &piece[buffer[i].start as usize..buffer[i + 1].start as usize];
            if let Some(token) = self.vocab.get(piece) {
                result.push(token.id);
            } else {
                self.encode_fallback(piece, buffer, result, fallback)?;
            }
        }
        Ok(())
    }

    #[cold]
    fn encode_fallback(
        &self, piece: &[u8], buffer: &mut Vec<RankedPart>, result: &mut Vec<TokenId>,
        fallback: &[Fallback],
    ) -> Result<(), EncodeError> {
        match (fallback, &self.unknown) {
            ([Fallback::Bytes, rest @ ..], _) => {
                let end = self
                    .end_of_word
                    .as_ref()
                    .and_then(|suffix| piece.strip_suffix(suffix.as_bytes()))
                    .map_or(piece.len(), <[u8]>::len);
                let start = buffer.len();
                buffer.extend((0..end).map(RankedPart::new));
                self.encode_pairs(piece, buffer, result, start, rest)?;
                buffer.truncate(start);
            }
            ([Fallback::Unknown, ..], Some(unknown)) => result.push(unknown.id),
            ([Fallback::Skip, ..], _) => {}
            _ => return Err(EncodeError::InvalidPiece(piece.into())),
        }
        Ok(())
    }

    /// Returns the score for the given token in piece between start and end of parts.
    #[inline(always)]
    fn get_rank(
        piece: &[u8], parts: &[RankedPart], start: usize, end: usize, ranks: &Vocabulary,
    ) -> TokenRank {
        if end < parts.len() {
            ranks
                .get(&piece[parts[start].start as usize..parts[end].start as usize])
                .map_or(TokenRank::MAX, |t| t.rank)
        } else {
            TokenRank::MAX
        }
    }

    /// Merges the given parts according to the BPE algorithm, prioritizing merges with the lowest score.
    #[inline(never)]
    fn merge_bpe_parts(
        piece: &[u8], parts: &mut Vec<RankedPart>, start: usize, ranks: &Vocabulary,
    ) {
        if parts.len() <= start + 1 {
            return;
        }
        let mut min_score = TokenRank::MAX;
        let mut i = start;
        for j in start..parts.len() - 1 {
            parts[j].rank = BytePair::get_rank(piece, &parts[..], j, j + 2, ranks);
            if parts[j].rank < min_score {
                (min_score, i) = (parts[j].rank, j);
            }
        }
        while min_score != TokenRank::MAX {
            if i > start {
                parts[i - 1].rank = BytePair::get_rank(piece, parts, i - 1, i + 2, ranks);
            }
            parts[i].rank = BytePair::get_rank(piece, parts, i, i + 3, ranks);
            parts.remove(i + 1);
            min_score = TokenRank::MAX;
            #[allow(clippy::needless_range_loop)]
            for j in start..parts.len() - 1 {
                if parts[j].rank < min_score {
                    (min_score, i) = (parts[j].rank, j);
                }
            }
        }
    }
}
impl BytePair {
    /// Encodes the given piece into a sequence of tokens using the BPE algorithm.
    ///
    /// This version uses a heap for tracking the merge candidates.
    ///
    /// Returns an error if no token for a part exists in the encoder, no unknown token id is set in the configuration, and no fallback is set.
    #[inline(never)]
    fn encode_pairs_heap<const CHARS: bool>(
        &self, part: &str, piece: &[u8], buffer: &mut Vec<RankedPart>, heap: &mut PieceHeap,
        state: &mut Vec<PartState>, result: &mut Vec<TokenId>,
    ) -> Result<(), EncodeError> {
        state.clear();
        let initial = |i: usize, start: usize, width: usize| PartState {
            start: start as u32,
            width: width as u32,
            prior: (i as u32).wrapping_sub(1),
            after: i as u32 + 1,
        };
        if CHARS {
            state.extend(
                part.char_indices().enumerate().map(|(i, (s, c))| initial(i, s, c.len_utf8())),
            );
        } else {
            state.extend((0..part.len()).map(|i| initial(i, i, 1)));
        }
        let last = state.last_mut().unwrap();
        last.width = piece.len() as u32 - last.start;
        last.after = u32::MAX;
        if state.len() > heap.index_bound() {
            *heap = PieceHeap::with_index_bound(state.len());
        } else {
            heap.clear();
        }
        for index in 0..state.len().saturating_sub(1) {
            let part = state[index];
            let next = state[part.after as usize];
            if let Some(token) =
                self.vocab.get(&piece[part.start as usize..(next.start + next.width) as usize])
            {
                heap.push(index as u32, MergePriority {
                    rank:  token.rank,
                    index: index as u32,
                });
            }
        }
        BytePair::merge_bpe_parts_heap(piece, heap, state, &self.vocab);
        let mut e = 0;
        while e != u32::MAX {
            let piece = &piece[state[e as usize].start as _
                ..(state[e as usize].start + state[e as usize].width) as _];
            if let Some(token) = self.vocab.get(piece) {
                result.push(token.id);
            } else {
                self.encode_fallback(piece, buffer, result, &self.fallback)?;
            }
            e = state[e as usize].after;
        }
        Ok(())
    }

    /// Merges the given parts according to the BPE algorithm, prioritizing merges with the lowest score.
    ///
    /// This version uses a heap for tracking the merge candidates.
    /// The additional allocation overhead compared to the linear search version is amortized for longer pieces.
    #[inline(never)]
    #[cold]
    fn merge_bpe_parts_heap(
        piece: &[u8], heap: &mut PieceHeap, state: &mut [PartState], ranks: &Vocabulary,
    ) {
        while let Some((index, _)) = heap.pop() {
            let right = state[index as usize].after;
            debug_assert_ne!(right, u32::MAX);
            if heap.contains(&right) {
                heap.remove(&right);
            }

            state[index as usize].width += state[right as usize].width;
            state[index as usize].after = state[right as usize].after;
            let after = state[index as usize].after;
            if after != u32::MAX {
                state[after as usize].prior = index;
            }

            BytePair::update_merge_candidate(piece, heap, state, ranks, index);
            let prior = state[index as usize].prior;
            if prior != u32::MAX {
                BytePair::update_merge_candidate(piece, heap, state, ranks, prior);
            }
        }
    }

    #[inline(always)]
    fn update_merge_candidate(
        piece: &[u8], heap: &mut PieceHeap, state: &[PartState], ranks: &Vocabulary, index: u32,
    ) {
        let part = state[index as usize];
        let rank = if part.after == u32::MAX {
            None
        } else {
            let next = state[part.after as usize];
            ranks
                .get(&piece[part.start as usize..(next.start + next.width) as usize])
                .map(|t| t.rank)
        };
        if let Some(rank) = rank {
            let priority = MergePriority { rank, index };
            if heap.contains(&index) {
                heap.update_key(&index, priority);
            } else {
                heap.push(index, priority);
            }
        } else if heap.contains(&index) {
            heap.remove(&index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kitoken;

    #[test]
    fn byte_merges_respect_competing_utf8_boundaries() {
        let encode = |merges: &[&[u8]]| {
            let vocab = merges
                .iter()
                .enumerate()
                .map(|(i, bytes)| (256 + i as TokenId, bytes.to_vec()).into())
                .chain((0..=255u8).map(|b| (TokenId::from(b), vec![b]).into()))
                .collect();
            Kitoken::new(
                Model::BytePair {
                    vocab,
                    chars: false,
                },
                vec![],
                Default::default(),
                Default::default(),
            )
            .unwrap()
            .encode("a\u{3042}bc", false)
            .unwrap()
        };
        let ch = b"\xe3\x81\x82";
        // A neighboring merge can consume part of the character before it forms.
        assert_eq!(encode(&[b"a\xe3", &ch[..2], ch]), [256, 0x81, 0x82, 98, 99]);
        // Forming the character too early would expose a better merge than "bc".
        assert_eq!(encode(&[b"\xe3\x81\x82b", b"bc", &ch[..2], ch]), [97, 259, 257]);
        assert_eq!(encode(&[&ch[1..], ch, b"\xe3\x81\x82b", b"bc"]), [97, 258, 99]);
    }
}
