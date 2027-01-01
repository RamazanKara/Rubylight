//! Borrowed fields of the DER certificates used by pairing and the native TLS pin.
//! Signature and pin verification belong to the caller.

const TAG_INTEGER: u8 = 0x02;
const TAG_BIT_STRING: u8 = 0x03;
const TAG_OID: u8 = 0x06;
const TAG_SEQUENCE: u8 = 0x30;
const TAG_CONTEXT_0: u8 = 0xa0;

/// (tag, content, whole element, rest).
pub type Tlv<'a> = (u8, &'a [u8], &'a [u8], &'a [u8]);

/// One tag-length-value at the start of `input`.
pub fn read(input: &[u8]) -> Option<Tlv<'_>> {
    let (&tag, after_tag) = input.split_first()?;
    let (&first, mut rest) = after_tag.split_first()?;
    let length = if first < 0x80 {
        first as usize
    } else {
        let count = (first & 0x7f) as usize;
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let mut length = 0usize;
        for &b in &rest[..count] {
            length = (length << 8) | b as usize;
        }
        rest = &rest[count..];
        length
    };
    if rest.len() < length {
        return None;
    }
    let header = input.len() - rest.len();
    Some((
        tag,
        &rest[..length],
        &input[..header + length],
        &rest[length..],
    ))
}

/// (content, rest) of an element that must have `tag`.
fn expect(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (actual, content, _, rest) = read(input)?;
    if actual != tag {
        return None;
    }
    Some((content, rest))
}

/// The parts of an X.509 certificate that pairing uses.
#[derive(Debug, Clone)]
pub struct Certificate<'a> {
    /// X.509 version (1, 2 or 3).
    pub version: u8,
    /// Full encoded SubjectPublicKeyInfo, including its tag and length.
    pub spki: &'a [u8],
    /// Raw DER-encoded `TBSCertificate` (including its `SEQUENCE` tag and length).
    pub tbs: &'a [u8],
    /// Outer `Certificate.signatureAlgorithm` OID bytes.
    pub signature_algorithm: &'a [u8],
    /// The signature value (the BIT STRING's bytes), which Moonlight pairing hashes.
    pub signature: &'a [u8],
    pub key_algorithm: &'a [u8],
    pub key_parameters: Option<&'a [u8]>,
    /// The subjectPublicKey BIT STRING's bytes: an RSAPublicKey or an EC point.
    pub public_key: &'a [u8],
}

pub fn parse_certificate(der: &[u8]) -> Option<Certificate<'_>> {
    let (certificate, rest) = expect(der, TAG_SEQUENCE)?;
    if !rest.is_empty() {
        return None;
    }
    let (tbs_tag, tbs, tbs_raw, after_tbs) = read(certificate)?;
    if tbs_tag != TAG_SEQUENCE {
        return None;
    }
    let (sig_alg, after_algorithm) = expect(after_tbs, TAG_SEQUENCE)?;
    let (signature_algorithm, _) = expect(sig_alg, TAG_OID)?;
    let (signature_raw, sig_trailing) = expect(after_algorithm, TAG_BIT_STRING)?;
    if !sig_trailing.is_empty() {
        return None;
    }
    let signature = bit_string(signature_raw)?;

    let mut fields = tbs;
    let version = if fields.first() == Some(&TAG_CONTEXT_0) {
        let (version, rest) = expect(fields, TAG_CONTEXT_0)?;
        let ([v @ 0..=2], []) = expect(version, TAG_INTEGER)? else {
            return None;
        };
        fields = rest;
        v + 1
    } else {
        1
    };
    // serialNumber, signature, issuer, validity, subject
    fields = expect(fields, TAG_INTEGER)?.1;
    let (tbs_sig_alg, after_tbs_sig) = expect(fields, TAG_SEQUENCE)?;
    let (tbs_sig_oid, _) = expect(tbs_sig_alg, TAG_OID)?;
    if tbs_sig_oid != signature_algorithm {
        return None;
    }
    fields = after_tbs_sig;
    for _ in 0..3 {
        fields = expect(fields, TAG_SEQUENCE)?.1;
    }
    let (TAG_SEQUENCE, spki, raw, _) = read(fields)? else {
        return None;
    };
    let (algorithm, key) = expect(spki, TAG_SEQUENCE)?;
    let (key_algorithm, parameters) = expect(algorithm, TAG_OID)?;
    let key_parameters = match read(parameters) {
        Some((TAG_OID, oid, _, [])) => Some(oid),
        _ => None,
    };
    let (public_key, key_trailing) = expect(key, TAG_BIT_STRING)?;
    if !key_trailing.is_empty() {
        return None;
    }
    Some(Certificate {
        version,
        spki: raw,
        tbs: tbs_raw,
        signature_algorithm,
        signature,
        key_algorithm,
        key_parameters,
        public_key: bit_string(public_key)?,
    })
}

fn bit_string(content: &[u8]) -> Option<&[u8]> {
    match content.split_first() {
        Some((0, bits)) => Some(bits),
        _ => None,
    }
}
