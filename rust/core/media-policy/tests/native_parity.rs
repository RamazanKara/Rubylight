//! The parity the PC makes is the native protocol's. Nightjar's test of the same name repairs with it.

use butterpollo_media_policy::packet::cauchy_encode;

#[path = "../../../../client/protocol/core/tests/native/vectors.rs"]
mod vectors;

#[test]
fn the_pc_makes_the_vectors() {
    let file = include_str!("../../../../client/protocol/core/tests/native/parity.txt");
    let mut checked = 0;
    for vector in vectors::vectors(file) {
        let n = |key| vector.fields[key].parse::<usize>().unwrap();
        let (data, parity, bytes) = (n("data"), n("parity"), n("bytes"));
        let byte = |i, j| (31 * i + 7 * j + i * j) as u8;
        let mut shards: Vec<Vec<u8>> = (0..data)
            .map(|i| (0..bytes).map(|j| byte(i, j)).collect())
            .collect();
        shards.resize(data + parity, vec![0; bytes]);
        cauchy_encode(&mut shards, data, parity).unwrap();
        assert!(shards[data..].concat() == vector.bytes, "{}", vector.name);
        checked += 1;
    }
    assert_eq!(checked, 5);
}
