//! Covers: a game's own from its store, or one made of a program's icon.

use anyhow::{Context, Result, ensure};
use std::{fs, io::Cursor, path::PathBuf};

/// The largest icon used, in pixels a side.
const LARGEST: u32 = 1024;
const BACKGROUND: [u8; 3] = [0x1b, 0x1e, 0x26];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cover {
    /// Sent as it is.
    Picture(PathBuf),
    /// A square PNG. Clients crop covers to 3:4, which would cut its sides off.
    Icon(PathBuf),
}

impl Cover {
    pub(crate) fn load(&self) -> Result<Vec<u8>> {
        match self {
            Self::Picture(path) => fs::read(path).with_context(|| path.display().to_string()),
            Self::Icon(path) => fs::read(path)
                .map_err(Into::into)
                .and_then(|icon| poster(&icon))
                .with_context(|| path.display().to_string()),
        }
    }
}

/// A PNG of 3:4 with the square PNG `icon` in its middle.
pub(crate) fn poster(icon: &[u8]) -> Result<Vec<u8>> {
    let mut decoder = png::Decoder::new(Cursor::new(icon));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let side = reader.info().width;
    ensure!(
        side == reader.info().height && (2..=LARGEST).contains(&side),
        "the icon has an unusual size"
    );
    ensure!(
        reader.output_color_type() == (png::ColorType::Rgba, png::BitDepth::Eight),
        "the icon has no colours"
    );
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .context("the icon is too large")?
    ];
    reader.next_frame(&mut pixels)?;

    // An even side makes the cover exactly 3:4.
    let unit = side.div_ceil(2);
    let (width, height) = (unit * 3, unit * 4);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    let mut cover = BACKGROUND.repeat(width as usize * height as usize);
    let rows = cover
        .chunks_exact_mut(width as usize * 3)
        .skip(top as usize)
        .zip(pixels.chunks_exact(side as usize * 4));
    for (row, icon) in rows {
        let row = row.as_chunks_mut::<3>().0.iter_mut().skip(left as usize);
        for (under, pixel) in row.zip(icon.as_chunks::<4>().0) {
            let [colour @ .., alpha] = pixel;
            for (under, over) in under.iter_mut().zip(colour) {
                let (over, alpha) = (u32::from(*over), u32::from(*alpha));
                let mixed = (over * alpha + u32::from(*under) * (255 - alpha) + 127) / 255;
                *under = u8::try_from(mixed)?;
            }
        }
    }

    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&cover)?;
    Ok(file)
}
