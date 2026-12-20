//! Frames in memory that the GPU reads directly: the graphics driver's own, or shared memory
//! pinned for it. From other memory, the driver first copies each frame into a buffer of its own.

use super::{Cuda, check_cuda, cuda, function};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{c_uint, c_void},
    fs::File,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::fs::MetadataExt,
    },
    ptr::{self, NonNull},
    sync::Arc,
};

/// Buffers kept at once. PipeWire gives a capture at most eight from gamescope.
const KEPT: usize = 8;

// As in `cuda.h`; the header used here has neither.
type Register = unsafe extern "C" fn(*mut c_void, usize, c_uint) -> cuda::CUresult;
type Unregister = unsafe extern "C" fn(*mut c_void) -> cuda::CUresult;

/// Whose memory a frame is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Memory {
    /// The graphics driver's own (a DMA-BUF), where the app drew the frame. The driver knows it
    /// already, and refuses to pin it.
    Graphics,
    /// Shared memory (a memfd) the frame was copied to, which has to be pinned.
    Shared,
}

/// Which memory a descriptor names: its device and number.
type Identity = (u64, u64);

struct Buffer {
    identity: Identity,
    address: NonNull<c_void>,
    length: usize,
    memory: Memory,
}

/// The buffers of one capture.
pub(crate) struct Mapped {
    /// Oldest first.
    buffers: Vec<Buffer>,
    register: Register,
    unregister: Unregister,
    /// Declared last: the functions above live in it.
    cuda: Arc<Cuda>,
}

impl Mapped {
    pub(crate) fn new(cuda: &Arc<Cuda>) -> Result<Self> {
        Ok(Self {
            buffers: Vec::new(),
            register: function(&cuda._library, "cuMemHostRegister_v2")?,
            unregister: function(&cuda._library, "cuMemHostUnregister")?,
            cuda: cuda.clone(),
        })
    }

    /// The first `length` bytes of the memory `descriptor`, which the GPU can read directly.
    /// Slow the first time for each memory.
    pub(crate) fn view(
        &mut self,
        descriptor: BorrowedFd<'_>,
        memory: Memory,
        length: usize,
    ) -> Result<&[u8]> {
        let file = File::from(descriptor.try_clone_to_owned()?);
        let about = file.metadata()?;
        ensure!(
            length > 0 && about.len() >= length as u64,
            "a captured frame is larger than its memory"
        );
        let identity = (about.dev(), about.ino());
        let known = self
            .buffers
            .iter()
            .position(|buffer| buffer.identity == identity && buffer.length >= length);
        let place = match known {
            Some(place) => place,
            None => {
                if self.buffers.len() >= KEPT {
                    let oldest = self.buffers.remove(0);
                    self.release(&oldest);
                }
                let buffer = self.map(&file, identity, memory, length)?;
                self.buffers.push(buffer);
                self.buffers.len() - 1
            }
        };
        let buffer = self.buffers.get(place).context("unknown buffer")?;
        // SAFETY: The mapping is this long and stays until `self` is changed or dropped. The
        // app writes to it only after PipeWire gave the buffer back.
        Ok(unsafe { std::slice::from_raw_parts(buffer.address.as_ptr().cast(), length) })
    }

    fn map(
        &self,
        file: &File,
        identity: Identity,
        memory: Memory,
        length: usize,
    ) -> Result<Buffer> {
        let (access, flags) = match memory {
            Memory::Graphics => (libc::PROT_READ, libc::MAP_SHARED),
            // Writable because CUDA can't register read-only memory on every PC.
            Memory::Shared => (
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
            ),
        };
        // SAFETY: A new mapping at a place the system chooses, which changes no other memory.
        let address =
            unsafe { libc::mmap(ptr::null_mut(), length, access, flags, file.as_raw_fd(), 0) };
        ensure!(
            address != libc::MAP_FAILED,
            "could not map a frame: {}",
            std::io::Error::last_os_error()
        );
        let address = NonNull::new(address).context("a frame mapped at no address")?;
        let registered = match memory {
            Memory::Graphics => Ok(()),
            Memory::Shared => self.cuda.current().and_then(|_current| {
                // SAFETY: The mapping just made, with the context current.
                let result = unsafe { (self.register)(address.as_ptr(), length, 0) };
                check_cuda(result, "read shared memory directly")
            }),
        };
        if let Err(error) = registered {
            // SAFETY: Only this function knows the mapping, and the GPU does not use it.
            unsafe { libc::munmap(address.as_ptr(), length) };
            return Err(error);
        }
        Ok(Buffer {
            identity,
            address,
            length,
            memory,
        })
    }

    fn release(&self, buffer: &Buffer) {
        let Ok(_current) = self.cuda.current() else {
            // Better kept than unmapped while the GPU may know it.
            return;
        };
        // SAFETY: `map` mapped exactly this memory, and registered it if it is shared. Uploads
        // wait for their end, so the GPU is done with it, and callers have removed the buffer or
        // are dropping `self`.
        unsafe {
            if buffer.memory == Memory::Graphics || (self.unregister)(buffer.address.as_ptr()) == 0
            {
                libc::munmap(buffer.address.as_ptr(), buffer.length);
            }
        }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        for buffer in &self.buffers {
            self.release(buffer);
        }
    }
}
