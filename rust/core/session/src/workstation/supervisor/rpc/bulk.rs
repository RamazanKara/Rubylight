//! Binary clipboard payloads following one authenticated RPC envelope. The
//! RPC mutex serializes both directions. Frame order is enforced by the pipe.
use crate::workstation::provider::clipboard::{Format, Item};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const MAX_TEXT_UTF16_BYTES: usize = 1024 * 1024;
pub const MAX_IMAGE_RGBA_BYTES: usize = 32 * 1024 * 1024;
const PART: usize = 60 * 1024;
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Text,
    Image,
    Files,
}
impl From<Kind> for Format {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Text => Self::Text,
            Kind::Image => Self::Image,
            Kind::Files => Self::Files,
        }
    }
}
impl From<Format> for Kind {
    fn from(kind: Format) -> Self {
        match kind {
            Format::Text => Self::Text,
            Format::Image => Self::Image,
            Format::Files => Self::Files,
        }
    }
}
#[derive(Default)]
pub struct Bytes(pub Vec<u8>);
pub fn wipe<T>(data: &mut [T])
where
    [T]: zeroize::Zeroize,
{
    zeroize::Zeroize::zeroize(data);
}
impl Drop for Bytes {
    fn drop(&mut self) {
        wipe(&mut self.0)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Payload {
    pub kind: Kind,
    width: u32,
    height: u32,
    size: usize,
    #[serde(skip)]
    data: Bytes,
}
impl Payload {
    pub fn from_item(item: &mut Item) -> Result<Self> {
        ensure!(item.validate().is_ok());
        let kind = item.format().into();
        let (width, height, bytes) = match item {
            Item::Text(s) => (0, 0, std::mem::take(s).into_bytes()),
            Item::Image {
                width,
                height,
                rgba,
            } => (*width, *height, std::mem::take(rgba)),
            Item::Files(_) => (0, 0, vec![]),
        };
        Ok(Self {
            kind,
            width,
            height,
            size: bytes.len(),
            data: Bytes(bytes),
        })
    }
    pub fn files(data: Bytes) -> Result<Self> {
        ensure!(!data.0.is_empty() && data.0.len() <= MAX_TEXT_UTF16_BYTES);
        Ok(Self {
            kind: Kind::Files,
            width: 0,
            height: 0,
            size: data.0.len(),
            data,
        })
    }
    /// Announces files the clipboard gets next: the worker takes a list only after this.
    pub fn pending() -> Self {
        Self {
            kind: Kind::Files,
            width: 0,
            height: 0,
            size: 0,
            data: Bytes::default(),
        }
    }
    pub fn pending_files(&self) -> bool {
        self.kind == Kind::Files && self.size == 0 && self.data.0.is_empty()
    }
    pub fn file_data(&self) -> Result<&[u8]> {
        ensure!(self.kind == Kind::Files && self.size == self.data.0.len());
        Ok(&self.data.0)
    }
    pub fn into_item(mut self) -> Result<Item> {
        ensure!(self.size == self.data.0.len());
        let bytes = std::mem::take(&mut self.data.0);
        let item = match self.kind {
            Kind::Text => Item::Text(String::from_utf8(bytes)?),
            Kind::Image => Item::Image {
                width: self.width,
                height: self.height,
                rgba: bytes,
            },
            Kind::Files => anyhow::bail!("file paths require local approval"),
        };
        ensure!(item.validate().is_ok());
        Ok(item)
    }
    fn check(&self) -> Result<()> {
        ensure!(match self.kind {
            Kind::Text => self.size > 0 && self.size <= MAX_TEXT_UTF16_BYTES * 3 / 2,
            Kind::Files => self.size <= MAX_TEXT_UTF16_BYTES,
            Kind::Image =>
                (1..=16384).contains(&self.width)
                    && (1..=16384).contains(&self.height)
                    && self.size <= MAX_IMAGE_RGBA_BYTES
                    && self.size == self.width as usize * self.height as usize * 4,
        });
        Ok(())
    }

    pub fn send_parts(&self, mut send: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        self.check()?;
        ensure!(self.data.0.len() == self.size);
        for part in self.data.0.chunks(PART) {
            send(part)?;
        }
        Ok(())
    }

    pub fn receive_parts(
        &mut self,
        mut receive: impl FnMut(&mut Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        self.check()?;
        ensure!(self.data.0.is_empty());
        self.data.0.reserve_exact(self.size);
        let mut part = Bytes(Vec::with_capacity(PART.min(self.size)));
        while self.data.0.len() < self.size {
            part.0.clear();
            receive(&mut part.0)?;
            ensure!(part.0.len() == PART.min(self.size - self.data.0.len()));
            self.data.0.extend_from_slice(&part.0);
            wipe(&mut part.0);
        }
        Ok(())
    }
}
