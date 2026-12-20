//! Shows the app's picture in a client's size: as large as fits, centred, with black around it.

use anyhow::{Context, Result, ensure};

/// Bytes of a BGRx pixel.
const PIXEL: usize = 4;
/// Threads that draw one frame.
const THREADS: usize = 4;

/// Where the app's picture goes in the client's.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fit {
    pub(crate) from: (u32, u32),
    pub(crate) to: (u32, u32),
    pub(crate) left: u32,
    pub(crate) top: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// For each of `to` pixels: the pixel of `from` before it, the one after it, and how much of the
/// latter to take, in 256ths.
fn samples(from: u32, to: u32) -> Vec<(usize, usize, u32)> {
    let last = u64::from(from) - 1;
    (0..u64::from(to))
        .map(|at| {
            let place = ((2 * at + 1) * u64::from(from) * 128 / u64::from(to)).saturating_sub(128);
            let before = (place >> 8).min(last);
            let after = (before + 1).min(last);
            (before as usize, after as usize, (place & 255) as u32)
        })
        .collect()
}

/// Mixes two pixels, each channel on its own.
fn mix(a: u32, b: u32, share: u32) -> u32 {
    const EVEN: u32 = 0x00ff_00ff;
    let even = ((a & EVEN) * (256 - share) + (b & EVEN) * share) >> 8;
    let odd = ((a >> 8) & EVEN) * (256 - share) + ((b >> 8) & EVEN) * share;
    (even & EVEN) | (odd & !EVEN)
}

/// Mixes two rows like `mix`. 16 bits hold every step: 255 * 256 at most.
fn mix_rows(a: &[[u8; PIXEL]], b: &[[u8; PIXEL]], share: u32, mixed: &mut [[u8; PIXEL]]) {
    let (of_a, of_b) = ((256 - share) as u16, share as u16);
    let bytes = a.as_flattened().iter().zip(b.as_flattened());
    for (mixed, (a, b)) in mixed.as_flattened_mut().iter_mut().zip(bytes) {
        *mixed = ((u16::from(*a) * of_a + u16::from(*b) * of_b) >> 8) as u8;
    }
}

fn pixel(row: &[[u8; PIXEL]], at: usize) -> u32 {
    row.get(at).map_or(0, |pixel| u32::from_le_bytes(*pixel))
}

impl Fit {
    pub(crate) fn new(from: (u32, u32), to: (u32, u32)) -> Result<Self> {
        ensure!(
            [from.0, from.1, to.0, to.1]
                .iter()
                .all(|side| (1..=16384).contains(side)),
            "a picture of an impossible size"
        );
        let (width, height) = if from.0 * to.1 > to.0 * from.1 {
            (to.0, (to.0 * from.1 / from.0).max(1))
        } else {
            ((to.1 * from.0 / from.1).max(1), to.1)
        };
        Ok(Self {
            from,
            to,
            left: (to.0 - width) / 2,
            top: (to.1 - height) / 2,
            width,
            height,
        })
    }

    /// The client's size.
    pub(crate) fn to(&self) -> (u32, u32) {
        self.to
    }

    /// Bytes from one drawn row to the next.
    pub(crate) fn stride(&self) -> usize {
        self.to.0 as usize * PIXEL
    }

    /// Draws `from`, a picture without gaps between its rows, into `to`.
    pub(crate) fn draw(&self, from: &[u8], to: &mut Vec<u8>) -> Result<()> {
        let source = self.from.0 as usize;
        let (from, _) = from.as_chunks::<PIXEL>();
        ensure!(
            from.len() == source * self.from.1 as usize,
            "a picture that is not as large as its size says"
        );
        to.resize(self.stride() * self.to.1 as usize, 0);
        let (columns, rows) = (
            samples(self.from.0, self.width),
            samples(self.from.1, self.height),
        );
        let stride = self.stride();
        let inside = to
            .get_mut(self.top as usize * stride..)
            .context("a picture outside its frame")?;
        let share = rows.len().div_ceil(THREADS);
        std::thread::scope(|scope| {
            for (rows, lines) in rows.chunks(share).zip(inside.chunks_mut(share * stride)) {
                let columns = &columns;
                scope.spawn(move || {
                    let mut mixed = vec![[0; PIXEL]; source];
                    for (&(above, below, down), line) in rows.iter().zip(lines.chunks_mut(stride)) {
                        let row = |at: usize| from.get(at * source..).unwrap_or_default();
                        // Whole rows first, which the compiler turns into many bytes at once.
                        mix_rows(row(above), row(below), down, &mut mixed);
                        let (line, _) = line.as_chunks_mut::<PIXEL>();
                        let line = line.iter_mut().skip(self.left as usize);
                        for (&(left, right, across), drawn) in columns.iter().zip(line) {
                            *drawn = mix(pixel(&mixed, left), pixel(&mixed, right), across)
                                .to_le_bytes();
                        }
                    }
                });
            }
        });
        Ok(())
    }

    /// Where a point of the client's picture is in the app's, inside it. The client counts in
    /// `of` steps from side to side.
    pub(crate) fn point(&self, at: (i16, i16), of: (i16, i16)) -> (f64, f64) {
        let place = |at: i16, of: i16, whole: u32, before: u32, size: u32, app: u32| {
            let at = f64::from(at) * f64::from(whole) / f64::from(of.max(1)) - f64::from(before);
            (at * f64::from(app) / f64::from(size)).clamp(0.0, f64::from(app) - 1.0)
        };
        (
            place(at.0, of.0, self.to.0, self.left, self.width, self.from.0),
            place(at.1, of.1, self.to.1, self.top, self.height, self.from.1),
        )
    }
}
