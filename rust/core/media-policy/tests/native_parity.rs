//! The GF(2^8) parity the PC makes is the native protocol's for blocks of up to 255 shards. Larger
//! ones have GF(2^16), which both sides take from `rubylight-wire`; Nightjar's test of the same
//! name has both.

use butterpollo_media_policy::packet::cauchy_encode;
use rubylight_protocol::native::picture::{Code, code};

#[path = "../../../../client/protocol/core/tests/native/vectors.rs"]
mod vectors;

#[test]
fn small_blocks_match_the_vectors() {
    let file = include_str!("../../../../client/protocol/core/tests/native/parity.txt");
    let mut checked = 0;
    for vector in vectors::vectors(file) {
        let n = |key| vector.fields[key].parse::<usize>().unwrap();
        let (data, parity, bytes) = (n("data"), n("parity"), n("bytes"));
        if code(data as u16, parity as u16) != Code::Gf8 {
            continue;
        }
        let byte = |i, j| (31 * i + 7 * j + i * j) as u8;
        let mut shards: Vec<Vec<u8>> = (0..data)
            .map(|i| (0..bytes).map(|j| byte(i, j)).collect())
            .collect();
        shards.resize(data + parity, vec![0; bytes]);
        cauchy_encode(&mut shards, data, parity).unwrap();
        assert!(shards[data..].concat() == vector.bytes, "{}", vector.name);
        checked += 1;
    }
    assert_eq!(checked, 4);
}
