//! The native protocol's parity as Nightjar repairs pictures with it, against the vectors that
//! `vectors.py` makes without this code.

use nightjar_core::fec::{FecError, ReedSolomon};
use proptest::collection::vec;
use proptest::prelude::*;

#[path = "../../core/tests/native/vectors.rs"]
mod vectors;

fn parity(data: &[Vec<u8>], parity: usize) -> Vec<Vec<u8>> {
    let bytes = data[0].len();
    let mut shards = data.to_vec();
    shards.resize(data.len() + parity, vec![0; bytes]);
    let mut all: Vec<_> = shards.iter_mut().map(Vec::as_mut_slice).collect();
    let code = ReedSolomon::new(data.len(), parity).unwrap();
    code.encode(&mut all, bytes).unwrap();
    shards.split_off(data.len())
}

/// Loses the shards `missing` names, data first, and wants them back, or the right refusal.
fn check(data: &[Vec<u8>], parity: &[Vec<u8>], missing: &[bool]) {
    let mut shards = [data, parity].concat();
    for (shard, missing) in shards.iter_mut().zip(missing) {
        if *missing {
            shard.fill(0xEE);
        }
    }
    let code = ReedSolomon::new(data.len(), parity.len()).unwrap();
    let result = code.decode(&mut shards, missing, data[0].len());
    let count = |missing: &[bool], what| missing.iter().filter(|m| **m == what).count();
    let (lost, there) = missing.split_at(data.len());
    if count(lost, true) <= count(there, false) {
        assert_eq!(result, Ok(()));
        assert!(shards[..data.len()] == *data);
    } else {
        assert_eq!(result, Err(FecError::TooFewShards));
    }
}

#[test]
fn nightjar_repairs_with_the_vectors() {
    let mut checked = 0;
    for vector in vectors::vectors(include_str!("../../core/tests/native/parity.txt")) {
        let n = |key| vector.fields[key].parse::<usize>().unwrap();
        let (count, spare, bytes) = (n("data"), n("parity"), n("bytes"));
        let byte = |i, j| (31 * i + 7 * j + i * j) as u8;
        let data: Vec<Vec<u8>> = (0..count)
            .map(|i| (0..bytes).map(|j| byte(i, j)).collect())
            .collect();
        let made = parity(&data, spare);
        assert!(made.concat() == vector.bytes, "{}", vector.name);
        // As many lost as it can bring back, once from the front and once spread.
        let most = count.min(spare);
        for step in [1, count / most] {
            let gone = |i: usize| i < count && i.is_multiple_of(step) && i / step < most;
            let missing: Vec<bool> = (0..count + spare).map(gone).collect();
            check(&data, &made, &missing);
        }
        checked += 1;
    }
    assert_eq!(checked, 5);
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// Blocks of every size, of even and odd shards, with any of them lost.
    #[test]
    fn any_block_comes_back(
        (data, missing) in (1usize..255, 1usize..80, 1usize..80).prop_flat_map(
            |(data, spare, bytes)| {
                let all = (data + spare).min(255);
                let loss = prop_oneof![0.0..0.2f64, 0.0..1.0f64];
                let missing = loss.prop_flat_map(move |loss| {
                    vec(proptest::bool::weighted(loss), all)
                });
                (vec(vec(any::<u8>(), bytes), data), missing)
            },
        ),
    ) {
        check(&data, &parity(&data, missing.len() - data.len()), &missing);
    }
}
