//! Byte-key hash map with length-sharding.

use alloc::vec::Vec;
use core::iter::FromIterator;

use hashbrown::HashMap;

use crate::TokenBytes;

#[derive(Clone)]
pub(crate) struct ByteMap<V> {
    map:    Vec<HashMap<TokenBytes, V>>,
    single: [Option<V>; 256],
    short:  [HashMap<u64, V>; 7],
    len:    usize,
}
impl<V: Clone + Copy> ByteMap<V> {
    #[inline(always)]
    pub(crate) fn get<'a, K: Into<&'a [u8]>>(&self, key: K) -> Option<&V> {
        let key = key.into();
        if key.len() == 1 {
            return self.single[key[0] as usize].as_ref();
        }
        if (2..=8).contains(&key.len()) {
            return self.short[key.len() - 2].get(&Self::packed(key));
        }
        self.map.get(key.len()).and_then(|m| m.get(key))
    }

    #[inline(always)]
    fn packed(key: &[u8]) -> u64 {
        // Lengths have separate maps, so the two loads can overlap.
        if key.len() >= 4 {
            let lo = u32::from_ne_bytes(key[..4].try_into().unwrap());
            let hi = u32::from_ne_bytes(key[key.len() - 4..].try_into().unwrap());
            u64::from(lo) | (u64::from(hi) << 32)
        } else {
            let lo = u16::from_ne_bytes(key[..2].try_into().unwrap());
            u64::from(lo) | (u64::from(key[key.len() - 1]) << 16)
        }
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&[u8], V)> + '_ {
        self.map.iter().flatten().map(|(k, v)| (k.as_slice(), *v))
    }

    #[inline(always)]
    pub(crate) fn keys(&self) -> impl Iterator<Item = &TokenBytes> + '_ {
        self.map.iter().flatten().map(|(v, _)| v)
    }
}
impl<V: Copy> FromIterator<(TokenBytes, V)> for ByteMap<V> {
    fn from_iter<T: IntoIterator<Item = (TokenBytes, V)>>(iter: T) -> Self {
        let entries = iter.into_iter().collect::<Vec<_>>();
        let max = entries.iter().map(|(key, _)| key.len()).max().unwrap_or_default();
        let mut map = Vec::with_capacity(max + 1);
        map.resize_with(max + 1, || HashMap::with_capacity(0));
        for (key, value) in entries {
            map[key.len()].insert(key, value);
        }
        let len = map.iter().map(HashMap::len).sum();
        let mut single = [None; 256];
        if let Some(bytes) = map.get(1) {
            for (key, &value) in bytes {
                single[key[0] as usize] = Some(value);
            }
        }
        let short = core::array::from_fn(|i| {
            map.get(i + 2)
                .into_iter()
                .flatten()
                .map(|(key, &value)| (Self::packed(key), value))
                .collect()
        });
        Self {
            map,
            single,
            short,
            len,
        }
    }
}
