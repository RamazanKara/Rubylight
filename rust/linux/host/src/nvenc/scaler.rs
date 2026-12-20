//! Draws a frame in a client's size without it leaving the GPU.

use super::{Cuda, PIXEL, Surface, check_cuda, cuda, function};
use crate::scale::Fit;
use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, ptr, sync::Arc};

/// scale.c for any NVIDIA GPU, ended by a zero byte as the driver expects.
const PROGRAM: &str = concat!(include_str!(concat!(env!("OUT_DIR"), "/scale.ptx")), "\0");
/// Pixels that one group of threads draws; scale.c has the same.
const BLOCK: (u32, u32) = (16, 8);

pub(crate) struct Scaler {
    module: cuda::CUmodule,
    program: cuda::CUfunction,
    stream: cuda::CUstream,
    launch: cuda::tcuLaunchKernel,
    wait: cuda::tcuStreamSynchronize,
    unload: cuda::tcuModuleUnload,
    destroy: cuda::tcuStreamDestroy_v2,
    /// Declared last: the functions above live in it.
    cuda: Arc<Cuda>,
}

impl Scaler {
    pub(crate) fn new(cuda: &Arc<Cuda>) -> Result<Self> {
        let library = &cuda._library;
        let load: cuda::tcuModuleLoadData = function(library, "cuModuleLoadData")?;
        let find: cuda::tcuModuleGetFunction = function(library, "cuModuleGetFunction")?;
        let create: cuda::tcuStreamCreate = function(library, "cuStreamCreate")?;
        let (load, find, create) = (
            load.context("cuModuleLoadData is missing")?,
            find.context("cuModuleGetFunction is missing")?,
            create.context("cuStreamCreate is missing")?,
        );
        let mut this = Self {
            module: ptr::null_mut(),
            program: ptr::null_mut(),
            stream: ptr::null_mut(),
            launch: function(library, "cuLaunchKernel")?,
            wait: function(library, "cuStreamSynchronize")?,
            unload: function(library, "cuModuleUnload")?,
            destroy: function(library, "cuStreamDestroy_v2")?,
            cuda: cuda.clone(),
        };
        let _current = cuda.current()?;
        // SAFETY: The context is current, the texts end with a zero byte, and the results go to
        // fields of the right types.
        unsafe {
            check_cuda(
                load(&raw mut this.module, PROGRAM.as_ptr().cast()),
                "load the scaler",
            )?;
            check_cuda(
                find(&raw mut this.program, this.module, c"scale".as_ptr()),
                "find the scaler",
            )?;
            check_cuda(create(&raw mut this.stream, 0), "make a queue")?;
        }
        Ok(this)
    }

    /// Draws `from` into `to` like `Fit::draw`, and waits until it is done.
    pub(crate) fn draw(&self, fit: &Fit, from: &Surface, to: &Surface) -> Result<()> {
        let size = |surface: &Surface| (surface.width as u32, surface.height as u32);
        ensure!(
            size(from) == fit.from && size(to) == fit.to,
            "a picture that is not as large as its size says"
        );
        ensure!(
            [from, to]
                .iter()
                .all(|surface| Arc::ptr_eq(&surface.cuda, &self.cuda)),
            "a picture of another GPU context"
        );
        let launch = self.launch.context("cuLaunchKernel is missing")?;
        let wait = self.wait.context("cuStreamSynchronize is missing")?;
        let mut memory = [from.memory, to.memory, from.pitch as u64, to.pitch as u64];
        let mut sizes = [
            fit.from.0, fit.from.1, fit.to.0, fit.to.1, fit.left, fit.top, fit.width, fit.height,
        ];
        let mut parameters = memory
            .iter_mut()
            .map(|value| ptr::from_mut(value).cast::<c_void>())
            .chain(sizes.iter_mut().map(|value| ptr::from_mut(value).cast()))
            .collect::<Vec<_>>();
        let _current = self.cuda.current()?;
        // SAFETY: The parameters are those of `scale` in scale.c, in order and size. It reads and
        // writes only inside the two surfaces, whose sizes were checked above and which stay
        // borrowed until the wait is over.
        unsafe {
            check_cuda(
                launch(
                    self.program,
                    fit.to.0.div_ceil(BLOCK.0),
                    fit.to.1.div_ceil(BLOCK.1),
                    1,
                    BLOCK.0,
                    BLOCK.1,
                    1,
                    0,
                    self.stream,
                    parameters.as_mut_ptr(),
                    ptr::null_mut(),
                ),
                "scale a frame",
            )?;
            check_cuda(wait(self.stream), "finish scaling a frame")
        }
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        let Ok(_current) = self.cuda.current() else {
            return;
        };
        // SAFETY: Both came from `new`, and `draw` waits for its work, so neither is in use.
        unsafe {
            if let (Some(destroy), false) = (self.destroy, self.stream.is_null()) {
                destroy(self.stream);
            }
            if let (Some(unload), false) = (self.unload, self.module.is_null()) {
                unload(self.module);
            }
        }
    }
}

const _: () = assert!(PIXEL == 4, "scale.c draws pixels of four bytes");
