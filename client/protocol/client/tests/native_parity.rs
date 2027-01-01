//! The native protocol's parity as Nightjar repairs pictures with it: both codes, each for the sizes
//! of block that ask for it, against the vectors that `vectors.py` makes without this code.

use nightjar_core::fec::{FecError, ReedSolomon};
use proptest::collection::vec;
use proptest::prelude::*;
use rubylight_protocol::native::picture::{Code, code};
use rubylight_wire::fec::{Gf16Decoder, Gf16Encoder};

#[path = "../../core/tests/native/vectors.rs"]
mod vectors;

fn parity(data: &[Vec<u8>], parity: usize) -> Vec<Vec<u8>> {
    let bytes = data[0].len();
    match code(data.len() as u16, parity as u16) {
        Code::Gf8 => {
            let mut shards = data.to_vec();
            shards.resize(data.len() + parity, vec![0; bytes]);
            let mut all: Vec<_> = shards.iter_mut().map(Vec::as_mut_slice).collect();
            let code = ReedSolomon::new(data.len(), parity).unwrap();
            code.encode(&mut all, bytes).unwrap();
            shards.split_off(data.len())
        }
        Code::Gf16 => {
            let mut encoder = Gf16Encoder::new(data.len(), parity, bytes, true).unwrap();
            for shard in data {
                encoder.add_original_shard(shard).unwrap();
            }
            let result = encoder.encode().unwrap();
            result.recovery_iter().map(<[u8]>::to_vec).collect()
        }
    }
}

/// Repairs `data` from what `missing` says is there, data first.
fn repair(data: &mut [Vec<u8>], parity: &[Vec<u8>], missing: &[bool]) -> Result<(), FecError> {
    let (count, bytes) = (data.len(), data[0].len());
    match code(count as u16, parity.len() as u16) {
        Code::Gf8 => {
            let mut shards = [data, parity].concat();
            let code = ReedSolomon::new(count, parity.len()).unwrap();
            code.decode(&mut shards, missing, bytes)?;
            data.clone_from_slice(&shards[..count]);
            Ok(())
        }
        Code::Gf16 => {
            let have: Vec<bool> = missing[..count].iter().map(|missing| !missing).collect();
            let there = parity.iter().map(Vec::as_slice).enumerate();
            let there: Vec<_> = there.filter(|(j, _)| !missing[count + j]).collect();
            let mut data: Vec<_> = data.iter_mut().map(Vec::as_mut_slice).collect();
            Gf16Decoder::default().reconstruct(parity.len(), &mut data, &have, &there)
        }
    }
}

/// Loses the shards `missing` names and wants them back, or the right refusal.
fn check(data: &[Vec<u8>], parity: &[Vec<u8>], missing: &[bool]) {
    let mut left = data.to_vec();
    for (shard, _) in left
        .iter_mut()
        .zip(missing)
        .filter(|(_, missing)| **missing)
    {
        shard.fill(0xEE);
    }
    let count = |missing: &[bool], what| missing.iter().filter(|m| **m == what).count();
    let (lost, there) = missing.split_at(data.len());
    let result = repair(&mut left, parity, missing);
    if count(lost, true) <= count(there, false) {
        assert_eq!(result, Ok(()));
        assert!(left == data);
    } else {
        assert_eq!(result, Err(FecError::TooFewShards));
    }
}

#[test]
fn both_codes_match_the_vectors() {
    let (mut small, mut large) = (0, 0);
    for vector in vectors::vectors(include_str!("../../core/tests/native/parity.txt")) {
        let n = |key| vector.fields[key].parse::<usize>().unwrap();
        let (count, spare, bytes) = (n("data"), n("parity"), n("bytes"));
        let byte = |i, j| (31 * i + 7 * j + i * j) as u8;
        let data: Vec<Vec<u8>> = (0..count)
            .map(|i| (0..bytes).map(|j| byte(i, j)).collect())
            .collect();
        match (code(count as u16, spare as u16), n("code")) {
            (Code::Gf8, 8) => small += 1,
            (Code::Gf16, 16) => large += 1,
            wrong => panic!("{}: {wrong:?}", vector.name),
        }
        let made = parity(&data, spare);
        assert!(made.concat() == vector.bytes, "{}", vector.name);
        // As many lost as it can bring back, once from the front and once spread.
        let most = count.min(spare);
        for step in [1, count / most] {
            let gone = |i: usize| i < count && i.is_multiple_of(step) && i / step < most;
            let missing: Vec<bool> = (0..count + spare).map(gone).collect();
            check(&data, &made, &missing);
        }
    }
    assert_eq!((small, large), (4, 4));
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// Blocks of every size around the border, with any shards lost.
    #[test]
    fn any_block_comes_back(
        (data, spare, missing) in (1usize..300, 1usize..80, 1usize..40).prop_flat_map(
            |(data, spare, half)| {
                let loss = prop_oneof![0.0..0.2f64, 0.0..1.0f64];
                let missing = loss.prop_flat_map(move |loss| {
                    vec(proptest::bool::weighted(loss), data + spare)
                });
                (vec(vec(any::<u8>(), 2 * half), data), Just(spare), missing)
            },
        ),
    ) {
        check(&data, &parity(&data, spare), &missing);
    }
}
