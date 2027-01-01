//! The real encoder on synthetic pictures, judged by what a decoder makes of its output.

mod decode;
mod measure;
mod output;
mod pictures;
pub mod recovery;
mod size;

use super::*;
use crate::capture::Pixel;
use butterpollo_media_policy::dvr::nal;
use std::sync::MutexGuard;

/// One media engine serves every test. In turns, none waits for another's pictures.
fn alone() -> MutexGuard<'static, ()> {
    static ENGINE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ENGINE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn stream(codec: u8, width: u32, height: u32) -> Negotiated {
    Negotiated {
        width,
        height,
        fps: 60,
        codec,
        bitrate_kbps: 20_000,
        // BT.709 in the limited range, as Moonlight asks for.
        csc_mode: 2,
        ..Negotiated::default()
    }
}

/// Encodes pictures one after the other and gives what came out of each.
fn encode(encoder: &mut Encoder, image: &GpuImage, idr: bool) -> Vec<Encoded> {
    let mut out = encoder.encode_gpu(image, idr, 0).unwrap();
    out.extend(encoder.finish().unwrap());
    out
}

/// The unit types of an Annex B picture.
fn units(codec: u8, bytes: &[u8]) -> Vec<u8> {
    nal::units(bytes)
        .filter_map(|unit| {
            if codec == 0 {
                nal::h264_type(unit)
            } else {
                nal::hevc_type(unit)
            }
        })
        .collect()
}
