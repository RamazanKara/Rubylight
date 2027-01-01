//! Reads the byte vectors beside this file, for every test that uses them. Its users take it in
//! with `#[path]`.
//!
//! A file is blocks with an empty line between them: a name, then lines of `key value`, the last
//! of them `hex`. Bytes are hexadecimal and `-` is none. `5a*4096`, a byte, number or group with
//! how often it comes, keeps the largest ones short; a space joins it to other bytes.
#![allow(dead_code, reason = "no user needs all of it")]

use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

pub struct Vector {
    pub name: &'static str,
    pub fields: BTreeMap<&'static str, &'static str>,
    pub bytes: Vec<u8>,
}

pub fn vectors(file: &'static str) -> Vec<Vector> {
    let blocks = file.split("\n\n").filter_map(|block| {
        let mut lines = block.lines().filter(|line| !line.starts_with('#'));
        let name = lines.next()?;
        let mut fields: BTreeMap<_, _> = lines.map(|line| line.split_once(' ').unwrap()).collect();
        let bytes = hex(fields.remove("hex").unwrap());
        Some(Vector {
            name,
            fields,
            bytes,
        })
    });
    let all: Vec<Vector> = blocks.collect();
    assert!(all.len() > 3);
    all
}

/// The parts of `text` between `by`, each as often as it says.
pub fn parts(text: &str, by: char) -> Vec<&str> {
    if text == "-" {
        return Vec::new();
    }
    text.split(by)
        .flat_map(|part| {
            let (part, count) = part.split_once('*').unwrap_or((part, "1"));
            std::iter::repeat_n(part, count.parse().unwrap())
        })
        .collect()
}

pub fn hex(text: &str) -> Vec<u8> {
    let digits: String = parts(text, ' ').concat();
    let (pairs, []) = digits.as_bytes().as_chunks::<2>() else {
        panic!("half a byte in {text}");
    };
    let byte = |pair: &[u8; 2]| u8::from_str_radix(str::from_utf8(pair).unwrap(), 16).unwrap();
    pairs.iter().map(byte).collect()
}

/// The bytes of a file's vectors up to a datagram's size, to start from with broken ones.
pub fn seeds(file: &'static str) -> Vec<Vec<u8>> {
    let bytes = vectors(file).into_iter().map(|vector| vector.bytes);
    bytes.filter(|bytes| bytes.len() <= 1200).collect()
}
