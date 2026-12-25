//! GPU load like a game's: a heavy full-screen pixel shader drawn to an
//! offscreen target, uncapped or at a frame rate. For measuring how the
//! host's conversion and encoding fare beside a busy GPU. Not packaged.
//!
//! usage: gpu_load SECONDS ITERATIONS [FPS] [DRAWS]
#[cfg(windows)]
#[path = "support/game_load.rs"]
mod game_load;
#[cfg(windows)]
#[path = "support/hlsl.rs"]
mod hlsl;

#[cfg(not(windows))]
fn main() {
    eprintln!("This probe requires Windows.");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use std::time::{Duration, Instant};
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args
        .next()
        .context("usage: gpu_load SECONDS ITERATIONS [FPS] [DRAWS]")?
        .parse()?;
    let load = game_load::Load {
        iterations: args.next().context("iterations required")?.parse()?,
        fps: args
            .next()
            .filter(|s| s != "0")
            .map(|s| s.parse())
            .transpose()?,
        draws: args.next().map_or(Ok(1), |s| s.parse())?,
    };
    let mut gpu_ms = vec![];
    // From the first picture on: creating the device and the shaders is no part of the load.
    let mut start = None;
    game_load::run(None, Duration::from_secs(seconds), &load, |ms| {
        start.get_or_insert_with(|| Instant::now() - Duration::from_secs_f64(ms / 1000.));
        gpu_ms.push(ms);
        true
    })?;
    let elapsed = start.map_or(0., |start| start.elapsed().as_secs_f64());
    let frame = gpu_ms.len();
    gpu_ms.sort_by(f64::total_cmp);
    let fps = if elapsed > 0. {
        frame as f64 / elapsed
    } else {
        0.
    };
    let (p50, p95) = if gpu_ms.is_empty() {
        (0., 0.)
    } else {
        (gpu_ms[frame / 2], gpu_ms[frame * 95 / 100])
    };
    println!(
        "{{\"frames\":{frame},\"fps\":{fps:.1},\"frame_ms_p50\":{p50:.3},\"frame_ms_p95\":{p95:.3}}}"
    );
    Ok(())
}
