//! VideoToolbox samples as Annex B NAL units or low-overhead AV1 OBUs.

mod ordering;

use super::plan::Codec;
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::frame_pool;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    CMVideoFormatDescriptionGetHEVCParameterSetAtIndex, kCMSampleAttachmentKey_NotSync,
};
use std::ptr::{NonNull, null};

const START: [u8; 4] = [0, 0, 0, 1];

pub(super) struct Picture {
    pub bytes: Vec<u8>,
    pub keyframe: bool,
    pub token: Option<i64>,
}

pub(super) fn picture(sample: &CMSampleBuffer, codec: Codec) -> Result<Picture> {
    let (keyframe, token) = attachments(sample).unwrap_or((true, None));
    // SAFETY: `sample` is a live sample buffer; both getters retain what they return.
    let (data, format) = unsafe { (sample.data_buffer(), sample.format_description()) };
    let data = data.context("the encoder gave a picture without data")?;
    // SAFETY: `data` is a live block buffer.
    let length = unsafe { data.data_length() };
    ensure!(length > 0, "the encoder gave an empty picture");
    let sets = if keyframe && codec != Codec::Av1 {
        parameter_sets(
            &*format.context("the encoder gave a keyframe without its format")?,
            codec,
        )?
    } else {
        Vec::new()
    };
    let head: usize = sets.iter().map(|set| START.len() + set.len()).sum();
    let mut bytes = frame_pool::take(head + length);
    for set in &sets {
        bytes.extend_from_slice(&START);
        bytes.extend_from_slice(set);
    }
    let at = bytes.as_mut_ptr().wrapping_add(head);
    // SAFETY: `take` reserved `head + length` bytes, of which `head` are written, and the copy
    // writes exactly `length` more. They count as part of the vector only once it succeeded.
    unsafe {
        let to = NonNull::new(at.cast()).context("no memory for a picture")?;
        super::failure::check(
            data.copy_data_bytes(0, length, to),
            "an encoded picture could not be read",
        )?;
        bytes.set_len(head + length);
    }
    if codec == Codec::Av1 {
        validate_av1(&bytes, keyframe)?;
    } else {
        start_codes(&mut bytes[head..])?;
    }
    Ok(Picture {
        bytes,
        keyframe,
        token,
    })
}

/// A client joining on a keyframe must get the sequence in-band. A driver
/// returning only a container configuration record cannot serve this stream.
fn validate_av1(bytes: &[u8], keyframe: bool) -> Result<()> {
    use butterpollo_media_policy::dvr::av1;
    let (mut length, mut sequence, mut frame, mut header) = (0, false, false, false);
    for obu in av1::obus(bytes) {
        ensure!(obu.header[0] & 3 == 2, "AV1 requires sized OBUs");
        length += obu.sized_len();
        match obu.kind {
            av1::OBU_SEQUENCE_HEADER => {
                let info =
                    av1::sequence_header(obu.payload).context("invalid AV1 sequence header")?;
                ensure!(
                    info.profile == 0
                        && info.bit_depth() == 8
                        && info.subsampling_x
                        && info.subsampling_y
                        && !info.monochrome,
                    "unexpected AV1 colour format"
                );
                sequence = true;
            }
            3 if !obu.payload.is_empty() => header = true,
            4 if header && !obu.payload.is_empty() => frame = true,
            6 if !obu.payload.is_empty() => frame = true,
            _ => {}
        }
    }
    ensure!(
        length == bytes.len() && frame && (!keyframe || sequence),
        "the Mac's AV1 encoder did not return a complete streaming picture"
    );
    Ok(())
}

/// Turns the four-byte length before each unit into a start code.
fn start_codes(units: &mut [u8]) -> Result<()> {
    let mut at = 0;
    while at < units.len() {
        let length = units
            .get(at..at + START.len())
            .and_then(|length| <[u8; 4]>::try_from(length).ok())
            .context("the encoder cut a picture short")?;
        units[at..at + START.len()].copy_from_slice(&START);
        at = (u32::from_be_bytes(length) as usize)
            .checked_add(at + START.len())
            .filter(|&end| end <= units.len())
            .context("the encoder cut a picture short")?;
    }
    Ok(())
}

/// A sample is a keyframe unless its attachments say otherwise.
fn attachments(sample: &CMSampleBuffer) -> Option<(bool, Option<i64>)> {
    // SAFETY: The array holds a dictionary per sample, with string keys. The borrowed
    // values live no longer than the array. Only the integer token leaves the callback.
    unsafe {
        let all = sample.sample_attachments_array(false)?;
        if all.count() == 0 {
            return None;
        }
        let first = all
            .value_at_index(0)
            .cast::<CFDictionary<CFString, CFType>>()
            .as_ref()?;
        let keyframe = !first
            .get(kCMSampleAttachmentKey_NotSync)
            .and_then(|value| value.downcast::<CFBoolean>().ok())
            .is_some_and(|value| value.as_bool());
        let token = first
            .get(objc2_video_toolbox::kVTSampleAttachmentKey_RequireLTRAcknowledgementToken)
            .and_then(|value| value.downcast::<CFNumber>().ok())
            .and_then(|number| number.as_i64());
        Some((keyframe, token))
    }
}

fn parameter_sets(format: &CMFormatDescription, codec: Codec) -> Result<Vec<Vec<u8>>> {
    let read = |index: usize| -> Result<(Vec<u8>, usize)> {
        let (mut bytes, mut size, mut count, mut length) = (null(), 0, 0, 0);
        // SAFETY: Every out pointer is a live local of the type the function writes.
        let status = unsafe {
            match codec {
                Codec::Av1 => anyhow::bail!("AV1 has no NAL parameter sets"),
                Codec::H264 => CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    format,
                    index,
                    &mut bytes,
                    &mut size,
                    &mut count,
                    &mut length,
                ),
                Codec::Hevc => CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                    format,
                    index,
                    &mut bytes,
                    &mut size,
                    &mut count,
                    &mut length,
                ),
            }
        };
        super::failure::check(status, "the video's parameter sets could not be read")?;
        ensure!(length == 4, "unexpected {length}-byte unit lengths");
        ensure!(!bytes.is_null() && size > 0, "an empty parameter set");
        // SAFETY: The set belongs to `format`, which outlives this copy.
        let mut set = unsafe { std::slice::from_raw_parts(bytes, size) }.to_vec();
        if codec == Codec::H264 {
            ordering::restrict(&mut set);
        }
        Ok((set, count))
    };
    let (first, count) = read(0)?;
    let mut sets = vec![first];
    for index in 1..count {
        sets.push(read(index)?.0);
    }
    Ok(sets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn av1_probe_rejects_empty_truncated_and_container_only_samples() {
        for bytes in [&[][..], &[0x32, 2, 1], &[0x0a, 1, 1], &[0x32, 1, 1]] {
            assert!(validate_av1(bytes, true).is_err());
        }
        assert!(validate_av1(&[0x32, 1, 1], false).is_ok());
    }

    #[test]
    fn unit_lengths_become_start_codes() {
        let mut units = vec![0, 0, 0, 2, 0x65, 9, 0, 0, 0, 1, 0x41];
        start_codes(&mut units).unwrap();
        assert_eq!(units, [0, 0, 0, 1, 0x65, 9, 0, 0, 0, 1, 0x41]);
        assert!(start_codes(&mut [0, 0, 0, 9, 1]).is_err());
        assert!(start_codes(&mut [0, 0]).is_err());
    }
}
