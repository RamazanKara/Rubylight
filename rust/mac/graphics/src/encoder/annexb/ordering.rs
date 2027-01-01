//! Tell an H.264 decoder it can show every picture as soon as it arrives.

use butterpollo_media_policy::dvr::nal::{self, Bits};

/// VideoToolbox already sets bitstream_restriction_flag in low-latency mode.
/// The other mode can omit it even with frame reordering disabled. Only edit
/// the progressive, single-reference High Profile SPS it produces.
pub(super) fn restrict(unit: &mut Vec<u8>) {
    if nal::h264_type(unit) != Some(nal::H264_SPS) || unit.len() > 256 {
        return;
    }
    let mut data = nal::rbsp(&unit[1..]);
    if missing(&mut Bits::new(&data)).is_none() {
        return;
    }
    // Replace the absent restriction flag and the stop bit. Same limits as
    // low-latency mode, with room for the one reference named in this SPS.
    let fields = concat!(
        "11", // bitstream_restriction, motion_vectors_over_pic_boundaries
        "11", // max_bytes_per_pic_denom and max_bits_per_mb_denom = 0
        "000010000",
        "000010000", // horizontal and vertical log2_max_mv_length = 15
        "1",
        "010", // max_num_reorder_frames = 0, max_dec_frame_buffering = 1
        "1",   // rbsp_stop_one_bit
    );
    let start = data.len() * 8 - data[data.len() - 1].trailing_zeros() as usize - 2;
    data[(start + 1) / 8] &= !(1 << (7 - (start + 1) % 8)); // old stop bit
    data.resize((start + fields.len()).div_ceil(8), 0);
    for (i, bit) in fields.bytes().enumerate() {
        data[(start + i) / 8] |= (bit - b'0') << (7 - (start + i) % 8);
    }
    unit.truncate(1);
    let mut zeros = 0;
    for byte in data {
        if zeros == 2 && byte <= 3 {
            unit.push(3);
            zeros = 0;
        }
        unit.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
}

fn missing(bits: &mut Bits<'_>) -> Option<()> {
    if bits.u8(8)? != 100 {
        return None;
    }
    bits.skip(16)?; // constraints, level
    bits.ue()?; // sequence ID
    if bits.ue()? != 1 || bits.ue()? != 0 || bits.ue()? != 0 || bits.bits(2)? != 0 {
        return None; // 8-bit 4:2:0, no transform bypass or scaling lists
    }
    bits.ue()?; // frame_num width
    match bits.ue()? {
        0 => {
            bits.ue()?;
        }
        2 => {}
        _ => return None,
    }
    if bits.ue()? != 1 {
        return None;
    } // max_num_ref_frames
    bits.bit()?;
    bits.ue()?;
    bits.ue()?;
    if !bits.bit()? {
        return None;
    } // frame_mbs_only
    bits.bit()?;
    if bits.bit()? {
        for _ in 0..4 {
            bits.ue()?;
        } // cropping
    }
    // VUI with video signal information only, as produced by this encoder.
    if bits.bits(4)? != 0b1001 {
        return None;
    }
    bits.skip(4)?; // video format, range
    if bits.bit()? {
        bits.skip(24)?;
    } // colour description
    // No chroma location, timing, HRD, picture structure or restrictions.
    if bits.bits(6)? != 0 || !bits.bit()? {
        return None;
    }
    // The stop bit must be in the last byte, followed only by zero padding.
    if bits.skip(8).is_some() {
        return None;
    }
    while let Some(bit) = bits.bit() {
        if bit {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_restriction_is_added_and_the_colour_stays() {
        // 1440p120 on the media engine.
        let original = [
            0x27, 0x64, 0, 0x34, 0xac, 0x56, 0x80, 0x28, 0, 0xb5, 0xa6, 0xa0, 0x20, 0x20, 0x20,
            0x40,
        ];
        let mut unit = original.to_vec();
        restrict(&mut unit);
        assert_eq!(
            nal::h264_sps(&unit).unwrap(),
            nal::h264_sps(&original).unwrap()
        );
        let data = nal::rbsp(&unit[1..]);
        let mut bits = Bits::new(&data);
        bits.skip(112).unwrap();
        assert_eq!(bits.bits(2), Some(3));
        for value in [0, 0, 15, 15, 0, 1] {
            assert_eq!(bits.ue(), Some(value));
        }
        assert_eq!(bits.bit(), Some(true));
        let once = unit.clone();
        restrict(&mut unit);
        assert_eq!(unit, once);
        for end in 0..original.len() {
            let mut short = original[..end].to_vec();
            restrict(&mut short);
            assert_eq!(short, original[..end]);
        }
    }
}
