//! Cauchy Reed-Solomon GF(2^8) parity encoding with AVX-512+GFNI, AVX2+GFNI, AVX2, SSSE3,
//! and AArch64 NEON kernels.
//!
//! All SIMD kernels overwrite destination parity rows directly on source column 0 (eliminating a
//! separate zero-fill pass) and operate on raw pointer tables so both scattered `PacketBlock`s and
//! contiguous [`super::PacketSlab`]s share the same vectorized inner loops. Large blocks stripe
//! disjoint parity-row groups across the persistent packet worker pool.

use anyhow::{Result, bail};

use super::parallel;

pub(super) const fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0;
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        let top = a & 0x80;
        a <<= 1;
        if top != 0 {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    p
}
pub(super) const fn inverse(a: u8) -> u8 {
    let mut p = 1;
    let mut base = a;
    let mut exponent = 254;
    while exponent != 0 {
        if exponent & 1 != 0 {
            p = gf_mul(p, base);
        }
        base = gf_mul(base, base);
        exponent >>= 1;
    }
    p
}
const fn nibble_tables() -> [[u8; 32]; 256] {
    let mut tables = [[0; 32]; 256];
    let mut coefficient = 0;
    while coefficient < 256 {
        let mut i = 0;
        while i < 16 {
            tables[coefficient][i] = gf_mul(coefficient as u8, i as u8);
            tables[coefficient][16 + i] = gf_mul(coefficient as u8, (i << 4) as u8);
            i += 1;
        }
        coefficient += 1;
    }
    tables
}
static NIBBLES: [[u8; 32]; 256] = nibble_tables();
const fn inverses() -> [u8; 256] {
    let mut values = [0; 256];
    let mut i = 0;
    while i < 256 {
        values[i] = inverse(i as u8);
        i += 1;
    }
    values
}
pub(super) static INVERSES: [u8; 256] = inverses();
/// Index by (parity + column) XOR row, folding the Cauchy inverse into
/// the table so each GFNI broadcast needs only one lookup.
/// Each 8x8 bit matrix multiplies by the corresponding coefficient in
/// nanors' field (polynomial 0x11D, not GFNI's own 0x11B, so `gf2p8mulb` does
/// not apply), as `gf2p8affineqb` takes it: byte `7 - i` holds the input bits
/// that make output bit `i`.
const fn affine_matrices() -> [u64; 256] {
    let mut matrices = [0; 256];
    let mut key = 0;
    while key < 256 {
        let coefficient = inverse(key as u8);
        let mut matrix = 0u64;
        let mut input = 0;
        while input < 8 {
            let column = gf_mul(coefficient, 1 << input);
            let mut output = 0;
            while output < 8 {
                if (column >> output) & 1 != 0 {
                    matrix |= 1 << (8 * (7 - output) + input);
                }
                output += 1;
            }
            input += 1;
        }
        matrices[key] = matrix;
        key += 1;
    }
    matrices
}
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub(super) static AFFINE: [u64; 256] = affine_matrices();
static GFNI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Whether FEC parity may use GFNI where the CPU has it (`fec_gfni`). Both
/// paths produce the same bytes.
pub fn use_gfni(enabled: bool) {
    GFNI.store(enabled, std::sync::atomic::Ordering::Relaxed);
}
/// FEC parity is computed with GFNI: allowed, and the CPU has it and AVX2.
pub fn gfni_active() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        GFNI.load(std::sync::atomic::Ordering::Relaxed)
            && std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("gfni")
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}
/// FEC parity is computed with 512-bit AVX-512 + GFNI (`vgf2p8affineqb` on `zmm`).
pub fn avx512_gfni_active() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        gfni_active()
            && std::is_x86_feature_detected!("avx512f")
            && std::is_x86_feature_detected!("avx512bw")
            && std::is_x86_feature_detected!("avx512vl")
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}

pub(super) fn axpy(out: &mut [u8], input: &[u8], coefficient: u8) {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is available, and the caller passes equal-length slices.
        unsafe {
            axpy_avx2(out, input, &NIBBLES[coefficient as usize]);
        }
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("ssse3") {
        // SAFETY: SSSE3 is available, and the caller passes equal-length slices.
        unsafe {
            axpy_ssse3(out, input, &NIBBLES[coefficient as usize]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is mandatory on AArch64, and the caller passes equal-length slices.
        unsafe {
            axpy_neon(out, input, &NIBBLES[coefficient as usize]);
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let table = &NIBBLES[coefficient as usize];
        for (a, b) in out.iter_mut().zip(input) {
            *a ^= table[(b & 15) as usize] ^ table[16 + (b >> 4) as usize];
        }
    }
}
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
/// `out ^= coefficient * input` in GF(2^8), 32 bytes at a time.
///
/// # Safety
/// The CPU supports AVX2 and `input` is at least as long as `out`.
unsafe fn axpy_avx2(out: &mut [u8], input: &[u8], table: &[u8; 32]) {
    use std::arch::x86_64::*;
    // SAFETY: loads and stores stay below `out.len()`, which `input` covers,
    // and `table` holds the 32 bytes read.
    unsafe {
        let low = _mm256_broadcastsi128_si256(_mm_loadu_si128(table.as_ptr().cast()));
        let high = _mm256_broadcastsi128_si256(_mm_loadu_si128(table.as_ptr().add(16).cast()));
        let mask = _mm256_set1_epi8(15);
        let mut i = 0;
        while i + 32 <= out.len() {
            let b = _mm256_loadu_si256(input.as_ptr().add(i).cast());
            let p = _mm256_xor_si256(
                _mm256_shuffle_epi8(low, _mm256_and_si256(b, mask)),
                _mm256_shuffle_epi8(high, _mm256_and_si256(_mm256_srli_epi16::<4>(b), mask)),
            );
            let a = _mm256_loadu_si256(out.as_ptr().add(i).cast());
            _mm256_storeu_si256(out.as_mut_ptr().add(i).cast(), _mm256_xor_si256(a, p));
            i += 32;
        }
        for (a, b) in out[i..].iter_mut().zip(&input[i..]) {
            *a ^= table[(b & 15) as usize] ^ table[16 + (b >> 4) as usize];
        }
    }
}

/// Accumulate `ROWS` parity rows from every source shard at once using AVX2 nibble lookups.
///
/// Column 0 stores directly into destination rows without requiring a prior zero-fill pass.
///
/// # Safety
/// The CPU supports AVX2; `src` points to `data >= 1` readable buffers of `size` bytes, and
/// `dst` points to `ROWS` disjoint writable buffers of `size` bytes.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn parity_avx2_ptrs<const ROWS: usize>(
    src: &[*const u8],
    dst: &[*mut u8; ROWS],
    size: usize,
    first: usize,
    parity: usize,
) {
    use std::arch::x86_64::*;
    // SAFETY: caller guarantees every pointer covers `size` valid bytes and `dst` rows are disjoint.
    unsafe {
        let mask = _mm256_set1_epi8(15);
        for (column, &input_ptr) in src.iter().enumerate() {
            let coefficients: [u8; ROWS] =
                std::array::from_fn(|row| INVERSES[(parity + column) ^ (first + row)]);
            let low: [__m256i; ROWS] = std::array::from_fn(|row| {
                _mm256_broadcastsi128_si256(_mm_loadu_si128(
                    NIBBLES[coefficients[row] as usize].as_ptr().cast(),
                ))
            });
            let high: [__m256i; ROWS] = std::array::from_fn(|row| {
                _mm256_broadcastsi128_si256(_mm_loadu_si128(
                    NIBBLES[coefficients[row] as usize].as_ptr().add(16).cast(),
                ))
            });
            let mut position = 0;
            if column == 0 {
                while position + 32 <= size {
                    let value = _mm256_loadu_si256(input_ptr.add(position).cast());
                    let lo = _mm256_and_si256(value, mask);
                    let hi = _mm256_and_si256(_mm256_srli_epi16::<4>(value), mask);
                    for row in 0..ROWS {
                        let product = _mm256_xor_si256(
                            _mm256_shuffle_epi8(low[row], lo),
                            _mm256_shuffle_epi8(high[row], hi),
                        );
                        _mm256_storeu_si256(dst[row].add(position).cast(), product);
                    }
                    position += 32;
                }
                if position + 16 <= size {
                    let value = _mm_loadu_si128(input_ptr.add(position).cast());
                    let m128 = _mm256_castsi256_si128(mask);
                    let lo = _mm_and_si128(value, m128);
                    let hi = _mm_and_si128(_mm_srli_epi16::<4>(value), m128);
                    for row in 0..ROWS {
                        let product = _mm_xor_si128(
                            _mm_shuffle_epi8(_mm256_castsi256_si128(low[row]), lo),
                            _mm_shuffle_epi8(_mm256_castsi256_si128(high[row]), hi),
                        );
                        _mm_storeu_si128(dst[row].add(position).cast(), product);
                    }
                    position += 16;
                }
                if position + 8 <= size {
                    let value = _mm_loadl_epi64(input_ptr.add(position).cast());
                    let m128 = _mm256_castsi256_si128(mask);
                    let lo = _mm_and_si128(value, m128);
                    let hi = _mm_and_si128(_mm_srli_epi16::<4>(value), m128);
                    for row in 0..ROWS {
                        let product = _mm_xor_si128(
                            _mm_shuffle_epi8(_mm256_castsi256_si128(low[row]), lo),
                            _mm_shuffle_epi8(_mm256_castsi256_si128(high[row]), hi),
                        );
                        _mm_storel_epi64(dst[row].add(position).cast(), product);
                    }
                    position += 8;
                }
                while position < size {
                    let value = *input_ptr.add(position);
                    for row in 0..ROWS {
                        let table = &NIBBLES[coefficients[row] as usize];
                        *dst[row].add(position) =
                            table[(value & 15) as usize] ^ table[16 + (value >> 4) as usize];
                    }
                    position += 1;
                }
            } else {
                while position + 32 <= size {
                    let value = _mm256_loadu_si256(input_ptr.add(position).cast());
                    let lo = _mm256_and_si256(value, mask);
                    let hi = _mm256_and_si256(_mm256_srli_epi16::<4>(value), mask);
                    for row in 0..ROWS {
                        let product = _mm256_xor_si256(
                            _mm256_shuffle_epi8(low[row], lo),
                            _mm256_shuffle_epi8(high[row], hi),
                        );
                        let output = _mm256_loadu_si256(dst[row].add(position).cast());
                        _mm256_storeu_si256(
                            dst[row].add(position).cast(),
                            _mm256_xor_si256(output, product),
                        );
                    }
                    position += 32;
                }
                if position + 16 <= size {
                    let value = _mm_loadu_si128(input_ptr.add(position).cast());
                    let m128 = _mm256_castsi256_si128(mask);
                    let lo = _mm_and_si128(value, m128);
                    let hi = _mm_and_si128(_mm_srli_epi16::<4>(value), m128);
                    for row in 0..ROWS {
                        let product = _mm_xor_si128(
                            _mm_shuffle_epi8(_mm256_castsi256_si128(low[row]), lo),
                            _mm_shuffle_epi8(_mm256_castsi256_si128(high[row]), hi),
                        );
                        let output = _mm_loadu_si128(dst[row].add(position).cast());
                        _mm_storeu_si128(
                            dst[row].add(position).cast(),
                            _mm_xor_si128(output, product),
                        );
                    }
                    position += 16;
                }
                if position + 8 <= size {
                    let value = _mm_loadl_epi64(input_ptr.add(position).cast());
                    let m128 = _mm256_castsi256_si128(mask);
                    let lo = _mm_and_si128(value, m128);
                    let hi = _mm_and_si128(_mm_srli_epi16::<4>(value), m128);
                    for row in 0..ROWS {
                        let product = _mm_xor_si128(
                            _mm_shuffle_epi8(_mm256_castsi256_si128(low[row]), lo),
                            _mm_shuffle_epi8(_mm256_castsi256_si128(high[row]), hi),
                        );
                        let output = _mm_loadl_epi64(dst[row].add(position).cast());
                        _mm_storel_epi64(
                            dst[row].add(position).cast(),
                            _mm_xor_si128(output, product),
                        );
                    }
                    position += 8;
                }
                while position < size {
                    let value = *input_ptr.add(position);
                    for row in 0..ROWS {
                        let table = &NIBBLES[coefficients[row] as usize];
                        *dst[row].add(position) ^=
                            table[(value & 15) as usize] ^ table[16 + (value >> 4) as usize];
                    }
                    position += 1;
                }
            }
        }
    }
}

/// Register-accumulated 256-bit AVX2 + GFNI parity kernel (`ROWS` <= 4).
///
/// Sweeps `position` in 64-byte (`2 × 32B`) tiles on the outside and all `src` columns on the
/// inside, keeping `ROWS × 2` YMM accumulators in registers across every column so each parity
/// destination byte is written **once** instead of read-modify-written `data` times.
///
/// # Safety
/// As for [`parity_avx2_ptrs`], and the CPU supports AVX2 and GFNI.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,gfni")]
unsafe fn parity_gfni_ptrs<const ROWS: usize>(
    src: &[*const u8],
    dst: &[*mut u8; ROWS],
    size: usize,
    first: usize,
    parity: usize,
) {
    use std::arch::x86_64::*;
    // SAFETY: caller guarantees every pointer covers `size` valid bytes and `dst` rows are disjoint.
    unsafe {
        let mut position = 0;
        while position + 64 <= size {
            let mut acc0 = [_mm256_setzero_si256(); ROWS];
            let mut acc1 = [_mm256_setzero_si256(); ROWS];
            for (column, &input_ptr) in src.iter().enumerate() {
                let v0 = _mm256_loadu_si256(input_ptr.add(position).cast());
                let v1 = _mm256_loadu_si256(input_ptr.add(position + 32).cast());
                let col_key = parity + column;
                for row in 0..ROWS {
                    let m = _mm256_set1_epi64x(AFFINE[col_key ^ (first + row)] as i64);
                    acc0[row] =
                        _mm256_xor_si256(acc0[row], _mm256_gf2p8affine_epi64_epi8::<0>(v0, m));
                    acc1[row] =
                        _mm256_xor_si256(acc1[row], _mm256_gf2p8affine_epi64_epi8::<0>(v1, m));
                }
            }
            for row in 0..ROWS {
                _mm256_storeu_si256(dst[row].add(position).cast(), acc0[row]);
                _mm256_storeu_si256(dst[row].add(position + 32).cast(), acc1[row]);
            }
            position += 64;
        }
        if position + 32 <= size {
            let mut acc = [_mm256_setzero_si256(); ROWS];
            for (column, &input_ptr) in src.iter().enumerate() {
                let v = _mm256_loadu_si256(input_ptr.add(position).cast());
                let col_key = parity + column;
                for row in 0..ROWS {
                    let m = _mm256_set1_epi64x(AFFINE[col_key ^ (first + row)] as i64);
                    acc[row] = _mm256_xor_si256(acc[row], _mm256_gf2p8affine_epi64_epi8::<0>(v, m));
                }
            }
            for row in 0..ROWS {
                _mm256_storeu_si256(dst[row].add(position).cast(), acc[row]);
            }
            position += 32;
        }
        if position + 16 <= size {
            let mut acc = [_mm_setzero_si128(); ROWS];
            for (column, &input_ptr) in src.iter().enumerate() {
                let v = _mm_loadu_si128(input_ptr.add(position).cast());
                let col_key = parity + column;
                for row in 0..ROWS {
                    let m = _mm_set1_epi64x(AFFINE[col_key ^ (first + row)] as i64);
                    acc[row] = _mm_xor_si128(acc[row], _mm_gf2p8affine_epi64_epi8::<0>(v, m));
                }
            }
            for row in 0..ROWS {
                _mm_storeu_si128(dst[row].add(position).cast(), acc[row]);
            }
            position += 16;
        }
        if position + 8 <= size {
            let mut acc = [_mm_setzero_si128(); ROWS];
            for (column, &input_ptr) in src.iter().enumerate() {
                let v = _mm_loadl_epi64(input_ptr.add(position).cast());
                let col_key = parity + column;
                for row in 0..ROWS {
                    let m = _mm_set1_epi64x(AFFINE[col_key ^ (first + row)] as i64);
                    acc[row] = _mm_xor_si128(acc[row], _mm_gf2p8affine_epi64_epi8::<0>(v, m));
                }
            }
            for row in 0..ROWS {
                _mm_storel_epi64(dst[row].add(position).cast(), acc[row]);
            }
            position += 8;
        }
        while position < size {
            let mut acc = [0u8; ROWS];
            for (column, &input_ptr) in src.iter().enumerate() {
                let value = *input_ptr.add(position);
                let col_key = parity + column;
                for row in 0..ROWS {
                    let table = &NIBBLES[INVERSES[col_key ^ (first + row)] as usize];
                    acc[row] ^= table[(value & 15) as usize] ^ table[16 + (value >> 4) as usize];
                }
            }
            for row in 0..ROWS {
                *dst[row].add(position) = acc[row];
            }
            position += 1;
        }
    }
}

/// A whole tile of `N` consecutive 64-byte vectors for each row.
/// # Safety
/// Same as `parity_avx512_gfni_ptrs`. Each shard covers `position + 64 * N` bytes.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,gfni")]
unsafe fn parity_avx512_tile<const ROWS: usize, const N: usize>(
    src: &[*const u8],
    dst: &[*mut u8; ROWS],
    first: usize,
    parity: usize,
    position: usize,
) {
    use std::arch::x86_64::*;
    // SAFETY: the caller checked each shard covers this complete tile.
    unsafe {
        let mut acc = [[_mm512_setzero_si512(); N]; ROWS];
        for (column, &input_ptr) in src.iter().enumerate() {
            let input: [_; N] = std::array::from_fn(|i| {
                _mm512_loadu_si512(input_ptr.add(position + 64 * i).cast())
            });
            let col_key = parity + column;
            for row in 0..ROWS {
                let m = _mm512_set1_epi64(AFFINE[col_key ^ (first + row)] as i64);
                for (sum, &v) in acc[row].iter_mut().zip(&input) {
                    *sum = _mm512_xor_si512(*sum, _mm512_gf2p8affine_epi64_epi8::<0>(v, m));
                }
            }
        }
        for row in 0..ROWS {
            for (i, &v) in acc[row].iter().enumerate() {
                _mm512_storeu_si512(dst[row].add(position + 64 * i).cast(), v);
            }
        }
    }
}

/// Register-accumulated 512-bit AVX-512 + GFNI parity kernel (`ROWS` <= 4).
///
/// Sweeps `position` in 256-byte (`4 × 64B`) tiles on the outside and all `src` columns on the
/// inside, keeping `ROWS × 4` (16 of 32) ZMM accumulators in registers across every column.
/// Eliminates all destination loads and reduces destination stores by `data`× while amortizing
/// each affine matrix broadcast across 256 bytes.
///
/// # Safety
/// As for [`parity_avx2_ptrs`], and the CPU supports `avx512f`, `avx512bw`, `avx512vl`, and `gfni`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,gfni")]
unsafe fn parity_avx512_gfni_ptrs<const ROWS: usize>(
    src: &[*const u8],
    dst: &[*mut u8; ROWS],
    size: usize,
    first: usize,
    parity: usize,
) {
    use std::arch::x86_64::*;
    // SAFETY: as in `parity_avx2_ptrs`.
    unsafe {
        let mut position = 0;
        while position + 256 <= size {
            parity_avx512_tile::<ROWS, 4>(src, dst, first, parity, position);
            position += 256;
        }
        if position + 128 <= size {
            parity_avx512_tile::<ROWS, 2>(src, dst, first, parity, position);
            position += 128;
        }
        if position + 64 <= size {
            parity_avx512_tile::<ROWS, 1>(src, dst, first, parity, position);
            position += 64;
        }
        if position < size {
            // Fewer than 64 bytes remain. Only active lanes read or write memory.
            let mask = (1_u64 << (size - position)) - 1;
            let mut acc = [_mm512_setzero_si512(); ROWS];
            for (column, &input_ptr) in src.iter().enumerate() {
                let v = _mm512_maskz_loadu_epi8(mask, input_ptr.add(position).cast());
                let col_key = parity + column;
                for row in 0..ROWS {
                    let m = _mm512_set1_epi64(AFFINE[col_key ^ (first + row)] as i64);
                    acc[row] = _mm512_xor_si512(acc[row], _mm512_gf2p8affine_epi64_epi8::<0>(v, m));
                }
            }
            for row in 0..ROWS {
                _mm512_mask_storeu_epi8(dst[row].add(position).cast(), mask, acc[row]);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
enum SimdTier {
    Avx512Gfni,
    Avx2Gfni,
    Avx2,
}

#[cfg(target_arch = "x86_64")]
unsafe fn parity_rows_dispatch<const ROWS: usize>(
    tier: SimdTier,
    src: &[*const u8],
    dst: &[*mut u8],
    size: usize,
    first: usize,
    parity: usize,
) {
    let dst_arr: [*mut u8; ROWS] = std::array::from_fn(|i| dst[i]);
    // SAFETY: caller validates CPU tier and buffer invariants.
    unsafe {
        match tier {
            SimdTier::Avx512Gfni => {
                parity_avx512_gfni_ptrs::<ROWS>(src, &dst_arr, size, first, parity)
            }
            SimdTier::Avx2Gfni => parity_gfni_ptrs::<ROWS>(src, &dst_arr, size, first, parity),
            SimdTier::Avx2 => parity_avx2_ptrs::<ROWS>(src, &dst_arr, size, first, parity),
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
/// `out ^= coefficient * input` in GF(2^8), 16 bytes at a time.
///
/// # Safety
/// The CPU supports SSSE3 and `input` is at least as long as `out`.
unsafe fn axpy_ssse3(out: &mut [u8], input: &[u8], table: &[u8; 32]) {
    use std::arch::x86_64::*;
    // SAFETY: loads and stores stay below `out.len()`, which `input` covers,
    // and `table` holds the 32 bytes read.
    unsafe {
        let low = _mm_loadu_si128(table.as_ptr().cast());
        let high = _mm_loadu_si128(table.as_ptr().add(16).cast());
        let mask = _mm_set1_epi8(15);
        let mut i = 0;
        while i + 16 <= out.len() {
            let b = _mm_loadu_si128(input.as_ptr().add(i).cast());
            let p = _mm_xor_si128(
                _mm_shuffle_epi8(low, _mm_and_si128(b, mask)),
                _mm_shuffle_epi8(high, _mm_and_si128(_mm_srli_epi16::<4>(b), mask)),
            );
            let a = _mm_loadu_si128(out.as_ptr().add(i).cast());
            _mm_storeu_si128(out.as_mut_ptr().add(i).cast(), _mm_xor_si128(a, p));
            i += 16;
        }
        for (a, b) in out[i..].iter_mut().zip(&input[i..]) {
            *a ^= table[(b & 15) as usize] ^ table[16 + (b >> 4) as usize];
        }
    }
}

#[cfg(target_arch = "aarch64")]
/// `out ^= coefficient * input` in GF(2^8), 2x16-byte unrolled with NEON `vqtbl1q_u8`.
///
/// # Safety
/// `input` is at least as long as `out`.
unsafe fn axpy_neon(out: &mut [u8], input: &[u8], table: &[u8; 32]) {
    use std::arch::aarch64::*;
    // SAFETY: loads and stores stay below `out.len()`, which `input` covers,
    // and `table` holds the 32 bytes read.
    unsafe {
        let low = vld1q_u8(table.as_ptr());
        let high = vld1q_u8(table.as_ptr().add(16));
        let mask = vdupq_n_u8(15);
        let len = out.len();
        let (pa, pb) = (out.as_mut_ptr(), input.as_ptr());
        let mut i = 0;
        while i + 32 <= len {
            let b0 = vld1q_u8(pb.add(i));
            let b1 = vld1q_u8(pb.add(i + 16));
            let p0 = veorq_u8(
                vqtbl1q_u8(low, vandq_u8(b0, mask)),
                vqtbl1q_u8(high, vshrq_n_u8::<4>(b0)),
            );
            let p1 = veorq_u8(
                vqtbl1q_u8(low, vandq_u8(b1, mask)),
                vqtbl1q_u8(high, vshrq_n_u8::<4>(b1)),
            );
            let a0 = vld1q_u8(pa.add(i));
            let a1 = vld1q_u8(pa.add(i + 16));
            vst1q_u8(pa.add(i), veorq_u8(a0, p0));
            vst1q_u8(pa.add(i + 16), veorq_u8(a1, p1));
            i += 32;
        }
        if i + 16 <= len {
            let b = vld1q_u8(pb.add(i));
            let p = veorq_u8(
                vqtbl1q_u8(low, vandq_u8(b, mask)),
                vqtbl1q_u8(high, vshrq_n_u8::<4>(b)),
            );
            let a = vld1q_u8(pa.add(i));
            vst1q_u8(pa.add(i), veorq_u8(a, p));
            i += 16;
        }
        for (a, b) in out[i..].iter_mut().zip(&input[i..]) {
            *a ^= table[(b & 15) as usize] ^ table[16 + (b >> 4) as usize];
        }
    }
}

/// Accumulate `ROWS` parity rows from every source shard at once using AArch64 NEON
/// 2x16-byte unrolled nibble lookups.
///
/// Column 0 stores directly into destination rows without requiring a prior zero-fill pass.
///
/// # Safety
/// `src` points to `data >= 1` readable buffers of `size` bytes, and `dst` points to `ROWS`
/// disjoint writable buffers of `size` bytes.
#[cfg(target_arch = "aarch64")]
unsafe fn parity_neon_ptrs<const ROWS: usize>(
    src: &[*const u8],
    dst: &[*mut u8],
    size: usize,
    first: usize,
    parity: usize,
) {
    use std::arch::aarch64::*;
    let dst_arr: [*mut u8; ROWS] = std::array::from_fn(|i| dst[i]);
    // SAFETY: caller guarantees every pointer covers `size` valid bytes and `dst` rows are disjoint.
    unsafe {
        let mask = vdupq_n_u8(15);
        for (column, &input_ptr) in src.iter().enumerate() {
            let coefficients: [u8; ROWS] =
                std::array::from_fn(|row| INVERSES[(parity + column) ^ (first + row)]);
            let low: [uint8x16_t; ROWS] =
                std::array::from_fn(|row| vld1q_u8(NIBBLES[coefficients[row] as usize].as_ptr()));
            let high: [uint8x16_t; ROWS] = std::array::from_fn(|row| {
                vld1q_u8(NIBBLES[coefficients[row] as usize].as_ptr().add(16))
            });
            let mut position = 0;
            if column == 0 {
                while position + 32 <= size {
                    let v0 = vld1q_u8(input_ptr.add(position));
                    let v1 = vld1q_u8(input_ptr.add(position + 16));
                    let lo0 = vandq_u8(v0, mask);
                    let hi0 = vshrq_n_u8::<4>(v0);
                    let lo1 = vandq_u8(v1, mask);
                    let hi1 = vshrq_n_u8::<4>(v1);
                    for row in 0..ROWS {
                        let p0 = veorq_u8(vqtbl1q_u8(low[row], lo0), vqtbl1q_u8(high[row], hi0));
                        let p1 = veorq_u8(vqtbl1q_u8(low[row], lo1), vqtbl1q_u8(high[row], hi1));
                        vst1q_u8(dst_arr[row].add(position), p0);
                        vst1q_u8(dst_arr[row].add(position + 16), p1);
                    }
                    position += 32;
                }
                if position + 16 <= size {
                    let v = vld1q_u8(input_ptr.add(position));
                    let lo = vandq_u8(v, mask);
                    let hi = vshrq_n_u8::<4>(v);
                    for row in 0..ROWS {
                        let p = veorq_u8(vqtbl1q_u8(low[row], lo), vqtbl1q_u8(high[row], hi));
                        vst1q_u8(dst_arr[row].add(position), p);
                    }
                    position += 16;
                }
                while position < size {
                    let value = *input_ptr.add(position);
                    for row in 0..ROWS {
                        let table = &NIBBLES[coefficients[row] as usize];
                        *dst_arr[row].add(position) =
                            table[(value & 15) as usize] ^ table[16 + (value >> 4) as usize];
                    }
                    position += 1;
                }
            } else {
                while position + 32 <= size {
                    let v0 = vld1q_u8(input_ptr.add(position));
                    let v1 = vld1q_u8(input_ptr.add(position + 16));
                    let lo0 = vandq_u8(v0, mask);
                    let hi0 = vshrq_n_u8::<4>(v0);
                    let lo1 = vandq_u8(v1, mask);
                    let hi1 = vshrq_n_u8::<4>(v1);
                    for row in 0..ROWS {
                        let p0 = veorq_u8(vqtbl1q_u8(low[row], lo0), vqtbl1q_u8(high[row], hi0));
                        let p1 = veorq_u8(vqtbl1q_u8(low[row], lo1), vqtbl1q_u8(high[row], hi1));
                        let y0 = vld1q_u8(dst_arr[row].add(position));
                        let y1 = vld1q_u8(dst_arr[row].add(position + 16));
                        vst1q_u8(dst_arr[row].add(position), veorq_u8(y0, p0));
                        vst1q_u8(dst_arr[row].add(position + 16), veorq_u8(y1, p1));
                    }
                    position += 32;
                }
                if position + 16 <= size {
                    let v = vld1q_u8(input_ptr.add(position));
                    let lo = vandq_u8(v, mask);
                    let hi = vshrq_n_u8::<4>(v);
                    for row in 0..ROWS {
                        let p = veorq_u8(vqtbl1q_u8(low[row], lo), vqtbl1q_u8(high[row], hi));
                        let y = vld1q_u8(dst_arr[row].add(position));
                        vst1q_u8(dst_arr[row].add(position), veorq_u8(y, p));
                    }
                    position += 16;
                }
                while position < size {
                    let value = *input_ptr.add(position);
                    for row in 0..ROWS {
                        let table = &NIBBLES[coefficients[row] as usize];
                        *dst_arr[row].add(position) ^=
                            table[(value & 15) as usize] ^ table[16 + (value >> 4) as usize];
                    }
                    position += 1;
                }
            }
        }
    }
}

/// Send/Sync wrapper for raw pointer arrays strictly scoped inside [`encode_ptrs`].
struct PtrTables {
    src: [*const u8; 255],
    dst: [*mut u8; 255],
    data: usize,
    parity: usize,
    size: usize,
}
// SAFETY: `PtrTables` is only shared across threads inside `parallel::for_each`, where every
// worker reads immutable `src[..data]` and writes a disjoint sub-slice of `dst[..parity]`.
unsafe impl Sync for PtrTables {}

fn encode_ptrs(tables: &PtrTables, gfni: bool) {
    let data = tables.data;
    let parity = tables.parity;
    let size = tables.size;
    if parity == 0 || size == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        let use_gfni = gfni && std::is_x86_feature_detected!("gfni");
        let tier = if use_gfni
            && std::is_x86_feature_detected!("avx512f")
            && std::is_x86_feature_detected!("avx512bw")
            && std::is_x86_feature_detected!("avx512vl")
        {
            SimdTier::Avx512Gfni
        } else if use_gfni {
            SimdTier::Avx2Gfni
        } else {
            SimdTier::Avx2
        };
        const ROW_GROUP: usize = 4;
        let groups = parity.div_ceil(ROW_GROUP);
        let encode = |group: usize| {
            let first = group * ROW_GROUP;
            let src = &tables.src[..data];
            let dst = &tables.dst[first..(first + ROW_GROUP).min(parity)];
            // SAFETY: Each group owns disjoint rows. The caller checked the
            // pointers, the shard lengths and the CPU features for this tier.
            unsafe {
                match dst.len() {
                    4 => parity_rows_dispatch::<4>(tier, src, dst, size, first, parity),
                    3 => parity_rows_dispatch::<3>(tier, src, dst, size, first, parity),
                    2 => parity_rows_dispatch::<2>(tier, src, dst, size, first, parity),
                    1 => parity_rows_dispatch::<1>(tier, src, dst, size, first, parity),
                    _ => unreachable!(),
                }
            }
        };
        // Claim one group at a time. A delayed worker holds at most four
        // parity rows while the packetizer and its peers finish the others.
        if data * parity >= 2048 && parity >= ROW_GROUP * 2 {
            parallel::for_each(groups, encode);
        } else {
            (0..groups).for_each(encode);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = gfni;
        const ROW_GROUP: usize = 4;
        let groups = parity.div_ceil(ROW_GROUP);
        let encode = |group: usize| {
            let first = group * ROW_GROUP;
            let src = &tables.src[..data];
            let dst = &tables.dst[first..(first + ROW_GROUP).min(parity)];
            // SAFETY: Each group owns disjoint rows and pointers cover `size` bytes.
            unsafe {
                match dst.len() {
                    4 => parity_neon_ptrs::<4>(src, dst, size, first, parity),
                    3 => parity_neon_ptrs::<3>(src, dst, size, first, parity),
                    2 => parity_neon_ptrs::<2>(src, dst, size, first, parity),
                    1 => parity_neon_ptrs::<1>(src, dst, size, first, parity),
                    _ => unreachable!(),
                }
            }
        };
        if data * parity >= 2048 && parity >= ROW_GROUP * 2 {
            parallel::for_each(groups, encode);
        } else {
            (0..groups).for_each(encode);
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        #[cfg(not(target_arch = "x86_64"))]
        let _ = gfni;
        for row in 0..parity {
            // SAFETY: Each `dst[row]` is disjoint and `src[i]` is readable for `size` bytes.
            let out = unsafe { std::slice::from_raw_parts_mut(tables.dst[row], size) };
            out.fill(0);
            for i in 0..data {
                // SAFETY: `tables.src[i]` is valid for `size` readable bytes and disjoint from `out`.
                let input = unsafe { std::slice::from_raw_parts(tables.src[i], size) };
                let base = (parity + i) as u8 ^ row as u8;
                axpy(out, input, INVERSES[base as usize]);
            }
        }
    }
}

/// nanors uses a Cauchy matrix; the Vandermonde matrix used by many RS crates is not wire compatible.
pub fn cauchy_encode(shards: &mut [Vec<u8>], data: usize, parity: usize) -> Result<()> {
    cauchy_encode_offset::<0>(shards, data, parity)
}
pub(super) fn cauchy_encode_offset<const OFFSET: usize>(
    shards: &mut [Vec<u8>],
    data: usize,
    parity: usize,
) -> Result<()> {
    cauchy_encode_with::<OFFSET>(shards, data, parity, gfni_active())
}
/// [`cauchy_encode_offset`] with GFNI where the CPU has it, or without.
pub(super) fn cauchy_encode_with<const OFFSET: usize>(
    shards: &mut [Vec<u8>],
    data: usize,
    parity: usize,
    gfni: bool,
) -> Result<()> {
    if data == 0 || data + parity != shards.len() || data + parity > 255 {
        bail!("invalid Cauchy shard count");
    }
    let full_size = shards[0].len();
    if full_size < OFFSET || shards.iter().any(|s| s.len() != full_size) {
        bail!("unequal shard sizes");
    }
    let size = full_size - OFFSET;
    if parity == 0 || size == 0 {
        return Ok(());
    }
    let (source, dest) = shards.split_at_mut(data);
    let mut tables = PtrTables {
        src: [std::ptr::null(); 255],
        dst: [std::ptr::null_mut(); 255],
        data,
        parity,
        size,
    };
    for (i, s) in source.iter().enumerate() {
        // SAFETY: `OFFSET <= full_size`.
        tables.src[i] = unsafe { s.as_ptr().add(OFFSET) };
    }
    for (i, d) in dest.iter_mut().enumerate() {
        // SAFETY: `OFFSET <= full_size` and `dest` rows are disjoint.
        tables.dst[i] = unsafe { d.as_mut_ptr().add(OFFSET) };
    }
    encode_ptrs(&tables, gfni);
    Ok(())
}

/// Cauchy Reed-Solomon parity over a contiguous [`super::PacketSlab`] backing slice of
/// `(data + parity) * stride` bytes, coding `OFFSET..stride` of every shard.
pub fn cauchy_encode_slab<const OFFSET: usize>(
    slab: &mut [u8],
    stride: usize,
    data: usize,
    parity: usize,
) -> Result<()> {
    if data == 0 || data + parity > 255 || stride < OFFSET || slab.len() < (data + parity) * stride
    {
        bail!("invalid Cauchy slab parameters");
    }
    let size = stride - OFFSET;
    if parity == 0 || size == 0 {
        return Ok(());
    }
    let mut tables = PtrTables {
        src: [std::ptr::null(); 255],
        dst: [std::ptr::null_mut(); 255],
        data,
        parity,
        size,
    };
    let base = slab.as_mut_ptr();
    for i in 0..data {
        // SAFETY: `i * stride + OFFSET + size <= slab.len()`.
        tables.src[i] = unsafe { base.add(i * stride + OFFSET) };
    }
    for i in 0..parity {
        // SAFETY: `(data + i) * stride + OFFSET + size <= slab.len()`, disjoint from `src` and other `dst`.
        tables.dst[i] = unsafe { base.add((data + i) * stride + OFFSET) };
    }
    encode_ptrs(&tables, gfni_active());
    Ok(())
}
