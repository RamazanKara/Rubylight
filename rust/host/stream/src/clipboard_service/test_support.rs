//! The in-memory clipboard that tests reach instead of that of the PC running them.

/// The clipboard `/actions/clipboard` reaches in tests: in memory, with the
/// real one's checks and conversions. Only
/// `clipboard_images_travel_as_png_within_the_limit` and Nightjar's interop
/// test put an image there, each holding [`TURN`] while it does.
pub mod clipboard {
    use anyhow::Result;
    use butterpollo_session::clipboard_image::{self, ImageError};
    use std::sync::Mutex;
    pub static PNG: Mutex<Option<Vec<u8>>> = Mutex::new(None);
    /// One test at a time on the clipboard.
    pub static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    pub fn read() -> Result<String> {
        Ok(String::new())
    }
    pub fn write(_text: &str) -> Result<()> {
        Ok(())
    }
    pub fn read_png(max_bytes: usize) -> Result<Option<Vec<u8>>> {
        match PNG.lock().unwrap().clone() {
            Some(png) if png.len() > max_bytes => Err(ImageError::TooManyBytes {
                bytes: png.len(),
                max: max_bytes,
            }
            .into()),
            png => Ok(png),
        }
    }
    pub fn write_png(png: &[u8]) -> Result<()> {
        let image = clipboard_image::decode_png(png)?;
        *PNG.lock().unwrap() = Some(clipboard_image::encode_png(&image)?);
        Ok(())
    }
}
