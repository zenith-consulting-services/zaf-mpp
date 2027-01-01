//! Hash maps and sets for 32-bit object IDs.
//!
//! The IDs come from the file, so a hash that is the same on every run would
//! let a crafted file put all of them in one bucket. The standard library's
//! hash prevents that, but it is made for keys of any length and is slow for
//! four bytes. This one is `(a * id + b) >> 32` with `a` and `b` chosen at
//! random for each map. Dietzfelbinger's multiply-shift scheme of that form
//! is strongly universal for 32-bit keys: however the IDs were chosen, two of
//! them collide no more often than by chance.
//!
//! On `wasm32-unknown-unknown` the numbers are not random. That target has no
//! source of randomness, and the standard library takes its keys from memory
//! addresses, which can be the same on every run. IDs can then be chosen to
//! collide. The damage is bounded: a test with 1 million IDs chosen that way
//! took 2.5 seconds.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher, RandomState};

/// A map from object IDs.
pub(crate) type IdMap<V> = HashMap<i32, V, IdHashState>;
/// A set of object IDs.
pub(crate) type IdSet = HashSet<i32, IdHashState>;

/// The random numbers of one map.
#[derive(Debug, Clone, Copy)]
pub(crate) struct IdHashState {
    multiplier: u64,
    offset: u64,
}

impl Default for IdHashState {
    fn default() -> Self {
        // The standard library's source of randomness, where there is one.
        let random = RandomState::new();
        IdHashState {
            multiplier: random.hash_one(0u8),
            offset: random.hash_one(1u8),
        }
    }
}

impl BuildHasher for IdHashState {
    type Hasher = IdHasher;

    fn build_hasher(&self) -> IdHasher {
        IdHasher {
            state: *self,
            id: 0,
        }
    }
}

pub(crate) struct IdHasher {
    state: IdHashState,
    id: u32,
}

impl Hasher for IdHasher {
    fn write_i32(&mut self, id: i32) {
        self.id = id as u32;
    }

    fn write(&mut self, _: &[u8]) {
        unreachable!("only i32 keys are hashed");
    }

    fn finish(&self) -> u64 {
        let IdHashState { multiplier, offset } = self.state;
        let hash = multiplier
            .wrapping_mul(u64::from(self.id))
            .wrapping_add(offset);
        // The upper half is the hash. The map picks a bucket by the lowest
        // bits, so put it there.
        hash.rotate_left(32)
    }
}

/// An empty map with room for `capacity` IDs.
pub(crate) fn id_map<V>(capacity: usize) -> IdMap<V> {
    IdMap::with_capacity_and_hasher(capacity, IdHashState::default())
}

/// An empty set with room for `capacity` IDs.
pub(crate) fn id_set(capacity: usize) -> IdSet {
    IdSet::with_capacity_and_hasher(capacity, IdHashState::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most IDs that share one of 4096 buckets.
    fn fullest_bucket(ids: impl Iterator<Item = i32>) -> usize {
        // Fixed, so that the test gives the same result every time.
        let state = IdHashState {
            multiplier: 0x9E37_79B9_7F4A_7C15,
            offset: 0xD1B5_4A32_D192_ED03,
        };
        let mut buckets = vec![0usize; 4096];
        for id in ids {
            buckets[(state.hash_one(id) % 4096) as usize] += 1;
        }
        buckets.into_iter().max().unwrap_or(0)
    }

    #[test]
    fn patterned_ids_spread_over_the_buckets() {
        for step in [1, 7, 4096, 65_536, 1_000_000] {
            let ids = (0..2048).map(|i: i32| i.wrapping_mul(step));
            assert!(fullest_bucket(ids) < 64, "step {step}");
        }
    }

    #[test]
    fn a_map_finds_what_was_put_in() {
        let ids = [0, 1, -1, i32::MIN, i32::MAX, 1_000_000];
        let mut map = id_map(0);
        map.extend(ids.iter().map(|&id| (id, i64::from(id))));
        for id in ids {
            assert_eq!(map.get(&id), Some(&i64::from(id)));
        }
        assert_eq!(map.get(&2), None);
        assert!(id_set(0).is_empty());
    }
}
