//! Local modification 2026-12-23 to RamazanKara/Rubylight v8.1.0 (GPL-3.0-only).
//! Read seven colours from the existing compute conversion. Never wait for Hue.
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

const BYTES: u64 = 28;
const PERIOD: Duration = Duration::from_millis(20);

// Keep a fixed phase on variable-rate input. Skip missed ticks after stalls.
fn next_tick(due: Instant, now: Instant) -> Instant {
    let late = now.duration_since(due).as_nanos() % PERIOD.as_nanos();
    now + (PERIOD - Duration::from_nanos(late as u64))
}
type Colors = [u32; 7];
pub(super) struct Zones {
    // Drop first so a queued sample cannot outlive the shutdown signal.
    _lifetime: SyncSender<()>,
    root: ID3D12RootSignature,
    pass: ID3D12PipelineState,
    words: ID3D12Resource,
    readback: ID3D12Resource,
    fence: Option<u64>,
    due: Instant,
    tx: SyncSender<Colors>,
}

fn message(colors: Colors) -> String {
    let rgb: Vec<u8> = colors
        .into_iter()
        .flat_map(|x| {
            let [r, g, b, _] = x.to_le_bytes();
            [r, g, b]
        })
        .collect();
    format!(
        "{}\n",
        serde_json::json!({"command":"color","priority":110,
        "duration":1200,"origin":"Rubylight-Hue","color":rgb})
    )
}

// Dropping the converter disconnects this separate channel even when the
// sample queue still holds a colour. Never replay that colour after backoff.
fn active(stop: &Receiver<()>, delay: Duration) -> bool {
    matches!(
        stop.recv_timeout(delay),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    )
}

fn read_reply(reader: &mut impl BufRead, deadline: Instant) -> Result<()> {
    let mut line = Vec::new();
    loop {
        anyhow::ensure!(Instant::now() < deadline, "Hyperion reply timed out");
        let bytes = reader.fill_buf()?;
        anyhow::ensure!(!bytes.is_empty(), "Hyperion closed the connection");
        let end = bytes.iter().position(|&b| b == b'\n');
        let n = end.unwrap_or(bytes.len());
        anyhow::ensure!(line.len() + n <= 4096, "Hyperion reply too large");
        line.extend_from_slice(&bytes[..n]);
        reader.consume(n + usize::from(end.is_some()));
        if end.is_some() {
            anyhow::ensure!(Instant::now() <= deadline, "Hyperion reply timed out");
            let reply: serde_json::Value = serde_json::from_slice(&line)?;
            anyhow::ensure!(reply["success"] == true, "Hyperion rejected zone colours");
            return Ok(());
        }
    }
}

fn send_frames(rx: Receiver<Colors>, stop: Receiver<()>) {
    let timeout = Duration::from_millis(180);
    let mut conn = None;
    let Ok(mut colors) = rx.recv() else { return };
    while active(&stop, Duration::ZERO) {
        let result = (|| -> Result<()> {
            if conn.is_none() {
                let sock =
                    TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, 19444).into(), timeout)?;
                sock.set_read_timeout(Some(timeout))?;
                sock.set_write_timeout(Some(timeout))?;
                sock.set_nodelay(true)?;
                conn = Some(BufReader::new(sock));
            }
            let reader = conn.as_mut().unwrap();
            if !active(&stop, Duration::ZERO) {
                return Ok(());
            }
            reader.get_mut().write_all(message(colors).as_bytes())?;
            read_reply(reader, Instant::now() + timeout)
        })();
        if let Err(e) = result {
            tracing::warn!(error=%e,"Rubylight Hue offline");
            conn = None;
            if !active(&stop, Duration::from_secs(2)) {
                return;
            }
        }
        // A static desktop may not trigger a new conversion. Refresh only
        // while the converter owns the sender, never after session teardown.
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(next) => colors = next,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

impl Zones {
    pub(super) fn open(device: &ID3D12Device) -> Option<Self> {
        Self::new(device)
            .inspect_err(|e| tracing::warn!(error=%e,"Hue disabled"))
            .ok()
    }
    fn new(device: &ID3D12Device) -> Result<Self> {
        let root = root_signature_with(device, 0, 0, &hdr_stats::stats_parameters())?;
        let pass = pipeline(device, &root, b"hue_zones_cs\0")?;
        let words = focus_buffer(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            BYTES,
            D3D12_RESOURCE_STATE_COMMON,
        )?;
        let readback = focus_buffer(
            device,
            D3D12_HEAP_TYPE_READBACK,
            BYTES,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )?;
        let (tx, rx) = sync_channel(1);
        let (lifetime, stop) = sync_channel(0);
        std::thread::Builder::new()
            .name("Hue".into())
            .spawn(move || send_frames(rx, stop))?;
        tracing::info!(
            "Rubylight Hue enabled: 50 Hz, 32x32 samples per zone, seven zones via loopback"
        );
        Ok(Self {
            root,
            pass,
            words,
            readback,
            fence: None,
            due: Instant::now(),
            tx,
            _lifetime: lifetime,
        })
    }
    pub(super) fn retain(&self, work: &mut RetainedWork) {
        work.keep(&self.root);
        work.keep(&self.pass);
        work.keep(&self.words);
        work.keep(&self.readback);
    }
    pub(super) fn poll(&mut self, compute: &Compute) {
        let Some(f) = self.fence else { return };
        if !compute.completed(f) {
            return;
        }
        self.fence = None;
        // SAFETY: this is the only outstanding readback and its fence completed.
        unsafe {
            let mut p = std::ptr::null_mut();
            if self.readback.Map(0, None, Some(&mut p)).is_ok() {
                let colors = p.cast::<Colors>().read_unaligned();
                self.readback
                    .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                let _ = self.tx.try_send(colors);
            }
        }
    }
    pub(super) fn submitted(&mut self, f: u64) {
        self.fence = Some(f);
    }
    pub(super) fn record(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        config: u64,
        views: D3D12_GPU_DESCRIPTOR_HANDLE,
    ) -> bool {
        let now = Instant::now();
        if self.fence.is_some() || now < self.due {
            return false;
        }
        self.due = next_tick(self.due, now);
        // SAFETY: the conversion list still has the source heap bound. Retain all
        // resources through its existing completion fence, including on teardown.
        unsafe {
            let barrier = |from, to| {
                let mut b = [transition(&self.words, from, to)];
                list.ResourceBarrier(&b);
                drop_barriers(&mut b);
            };
            barrier(
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            );
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pass);
            list.SetComputeRootConstantBufferView(0, config);
            list.SetComputeRootDescriptorTable(1, views);
            list.SetComputeRootUnorderedAccessView(2, self.words.GetGPUVirtualAddress());
            list.Dispatch(7, 1, 1);
            barrier(
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            );
            list.CopyBufferRegion(&self.readback, 0, &self.words, 0, BYTES);
            barrier(
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_COMMON,
            );
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hue_shutdown_discards_queued_sample() {
        let (tx, rx) = sync_channel(1);
        let (life, stop) = sync_channel(0);
        tx.send([0; 7]).unwrap();
        assert!(active(&stop, Duration::ZERO));
        drop(life);
        assert!(!active(&stop, Duration::from_secs(2)));
        drop(tx);
        send_frames(rx, stop);
    }

    #[test]
    fn hue_reply_limits() {
        let until = Instant::now() + Duration::from_secs(1);
        let mut ok = &b"{\"success\":true}\nnext"[..];
        assert!(read_reply(&mut ok, until).is_ok());
        assert_eq!(ok, b"next");
        assert!(read_reply(&mut &[b'a'; 4097][..], until).is_err());
        assert!(read_reply(&mut &b"{}"[..], until).is_err());
        assert!(read_reply(&mut &b"{\"success\":true}\n"[..], Instant::now()).is_err());
    }

    #[test]
    fn hue_cadence() {
        let start = Instant::now();
        for fps in [35, 42, 50, 60, 84, 100, 120, 144] {
            let mut due = start;
            let mut count = 0;
            for frame in 0..fps * 10 {
                let now = start + Duration::from_nanos(frame * 1_000_000_000 / fps);
                if now >= due {
                    due = next_tick(due, now);
                    count += 1;
                }
            }
            assert_eq!(count, fps.min(50) * 10);
        }
        assert_eq!(
            next_tick(start, start + Duration::from_millis(1047)),
            start + Duration::from_millis(1060)
        );
    }
    #[test]
    #[ignore = "Uses a local D3D12 device with synthetic FP16 data"]
    fn hue_gpu() -> Result<()> {
        use crate::capture::{Device, GpuImage, Image, Pixel};
        let _com = crate::capture::ComGuard::new()?;
        let gpu = Device::new("")?;
        let compute = Compute::for_device(&gpu.device)?;
        let mut cv = Converter::new(compute.clone(), 320, 180, true)?;
        let mut zones = Zones::new(&compute.device)?;
        // Disconnect the network worker before submitting the synthetic image.
        let (tx, rx) = sync_channel(1);
        zones.tx = tx;
        cv.hue = Some(zones);
        let mut bytes = Vec::new();
        for y in 0..180 {
            for x in 0..320 {
                for v in [
                    if x < 160 { 3.0 } else { 0.0 },
                    if y >= 90 { 3.0 } else { 0.0 },
                    if x >= 160 { 3.0 } else { 0.0 },
                    1.0,
                ] {
                    bytes.extend(half::f16::from_f32(v).to_le_bytes());
                }
            }
        }
        let pixel = Pixel::RgbaF16;
        let image = GpuImage::upload_settled(
            &gpu,
            &Image {
                width: 320,
                height: 180,
                stride: 2560,
                bytes,
                captured: Instant::now(),
                pixel,
            },
        )?;
        cv.values = crate::gpu_color::constants(
            &butterpollo_media_policy::rtsp::Negotiated {
                width: 320,
                height: 180,
                codec: 1,
                hdr: true,
                ..Default::default()
            },
            (320, 180, pixel),
            [203., 1.],
            None,
        );
        let _frame = cv.convert(&compute.open(&image.texture)?, format(pixel), None, &image)?;
        let z = cv.hue.as_mut().unwrap();
        compute.wait(z.fence.unwrap())?;
        z.poll(&compute);
        let colors = rx.recv_timeout(Duration::from_secs(1))?;
        println!("HDR zones {colors:06x?}");
        // The middle region averages equal amounts of red and blue. The exact
        // midpoint is 127.5, with a small GPU-dependent gamma approximation.
        assert!(matches!(colors[3], 0x7f007f | 0x800080));
        assert_eq!(&colors[..3], &[0x00ffff, 0xff, 0xff]);
        assert_eq!(&colors[4..], &[0xff0000, 0xff0000, 0xffff00]);
        Ok(())
    }
    #[test]
    fn hue_packet() {
        let text = super::message([0x030201, 0, 0xff, 0xff00, 0xff0000, 0, 0xffffff]);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["color"],
            serde_json::json!([
                1, 2, 3, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255
            ])
        );
        assert!(text.ends_with('\n'));
    }
}
