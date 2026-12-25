//! What the copy test measured, judged and put into words. Knows nothing of a graphics card.
use std::fmt::Write;

/// The pictures of a virtual display, by what a copy of one has to move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Only in `--cost`.
    FullHd,
    Qhd,
    FourK,
    FourKHdr,
    /// 4K HDR in a render target of the copying device's own, which the graphics driver may keep
    /// compressed. A shared one usually isn't.
    FourKHdrOwn,
}
impl Size {
    pub const ALL: [Self; 4] = [Self::Qhd, Self::FourK, Self::FourKHdr, Self::FourKHdrOwn];

    /// Width, height and bytes of a pixel.
    pub fn picture(self) -> (u32, u32, u32) {
        match self {
            Self::FullHd => (1920, 1080, 4),
            Self::Qhd => (2560, 1440, 4),
            Self::FourK => (3840, 2160, 4),
            Self::FourKHdr | Self::FourKHdrOwn => (3840, 2160, 8),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::FullHd => "1080p",
            Self::Qhd => "1440p",
            Self::FourK => "4K",
            Self::FourKHdr => "4K HDR",
            Self::FourKHdrOwn => "4K HDR own",
        }
    }
    /// The size in megabytes, as the line to paste names it.
    fn megabytes(self) -> String {
        let (width, height, bytes) = self.picture();
        let own = if self == Self::FourKHdrOwn { "own" } else { "" };
        format!("{:.0}MB{own}", f64::from(width * height * bytes) / 1e6)
    }
}

/// Which part of the graphics card copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// The D3D12 copy queue: what `virtual_display_d3d12` turns on.
    Copy,
    /// A D3D12 compute queue: what this test is about.
    Compute,
    /// The 3D queue of a D3D12 device.
    Direct,
    /// The 3D queue of a D3D11 device: how a virtual display works without the setting.
    ThreeD,
}
impl Way {
    pub const ALL: [Self; 4] = [Self::Copy, Self::Compute, Self::Direct, Self::ThreeD];

    pub fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy engine",
            Self::Compute => "compute queue",
            Self::Direct => "D3D12 3D",
            Self::ThreeD => "D3D11 3D",
        }
    }
}

/// One size on one way, with an idle or a busy card. `way` is None for the load alone.
#[derive(Clone, Debug)]
pub struct Row {
    pub size: Size,
    pub busy: bool,
    pub way: Option<Way>,
    /// Milliseconds from handing in a copy to its end.
    pub times: Vec<f64>,
    /// Milliseconds the card itself worked on a copy, by its own clock.
    pub gpu: Vec<f64>,
    /// Pictures a second of the game-like load beside it.
    pub load: Option<f64>,
}

/// The value that `percent` of the sorted `times` do not exceed.
pub fn percentile(times: &[f64], percent: usize) -> f64 {
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    match sorted.len() {
        0 => f64::NAN,
        n => sorted[(n * percent).div_ceil(100).clamp(1, n) - 1],
    }
}

/// How the compute queue did. The limits were written down before the first measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Idle, 4K HDR: at least a fifth faster than the copy engine.
    pub faster: bool,
    /// Idle, every size: at most 0.3 ms slower than the 3D queue.
    pub no_slower_than_today: bool,
    /// Busy, every size: keeps three quarters of what the copy engine gains over the 3D queue.
    pub keeps_the_gain: bool,
    /// The load runs at least at 98 % of its speed beside the copy engine.
    pub spares_the_game: bool,
}
impl Verdict {
    pub fn helps(self) -> bool {
        self.faster && self.no_slower_than_today && self.keeps_the_gain && self.spares_the_game
    }
    fn word(self) -> &'static str {
        match (self.helps(), self.faster) {
            (true, _) => "helps",
            (false, true) => "mixed",
            (false, false) => "no-help",
        }
    }
}

/// Everything one run of the test found out.
pub struct Report {
    /// Name, IDs, driver and Windows build, for the line to paste.
    pub pc: String,
    pub rows: Vec<Row>,
}
impl Report {
    fn row(&self, size: Size, busy: bool, way: Option<Way>) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| (row.size, row.busy, row.way) == (size, busy, way))
    }
    fn time(&self, size: Size, busy: bool, way: Way, percent: usize) -> f64 {
        self.row(size, busy, Some(way))
            .map_or(f64::NAN, |row| percentile(&row.times, percent))
    }
    fn gpu(&self, size: Size, busy: bool, way: Way, percent: usize) -> f64 {
        self.row(size, busy, Some(way))
            .map_or(f64::NAN, |row| percentile(&row.gpu, percent))
    }
    /// The load's speed beside `way`, in percent of its speed alone.
    fn kept(&self, size: Size, way: Way) -> f64 {
        let load = |way| self.row(size, true, way).and_then(|row| row.load);
        match (load(Some(way)), load(None)) {
            (Some(beside), Some(alone)) if alone > 0. => 100. * beside / alone,
            _ => f64::NAN,
        }
    }

    /// Missing figures (NaN) never pass.
    pub fn verdict(&self) -> Verdict {
        let idle = |size, way| self.time(size, false, way, 50);
        let busy = |size, way| self.time(size, true, way, 95);
        Verdict {
            faster: idle(Size::FourKHdr, Way::Compute) <= 0.8 * idle(Size::FourKHdr, Way::Copy),
            no_slower_than_today: Size::ALL
                .iter()
                .all(|&size| idle(size, Way::Compute) <= idle(size, Way::ThreeD) + 0.3),
            keeps_the_gain: Size::ALL.iter().all(|&size| {
                let today = busy(size, Way::ThreeD);
                today - busy(size, Way::Compute) >= 0.75 * (today - busy(size, Way::Copy))
            }),
            spares_the_game: Size::ALL
                .iter()
                .all(|&size| self.kept(size, Way::Compute) >= 0.98 * self.kept(size, Way::Copy)),
        }
    }

    /// The table and what it means, for the window.
    pub fn words(&self) -> String {
        let mut out = String::new();
        let w = &mut out;
        for busy in [false, true] {
            let _ = writeln!(
                w,
                "\n{}\n{:10}{:>18}{:>18}{:>18}{:>18}",
                if busy {
                    "Beside a heavy game, time for one copy in ms: typical (slowest 5 %)"
                } else {
                    "Nothing else running, time for one copy in ms: typical (slowest 5 %)"
                },
                "",
                Way::Copy.name(),
                Way::Compute.name(),
                Way::Direct.name(),
                Way::ThreeD.name(),
            );
            for size in Size::ALL {
                let _ = write!(w, "{:10}", size.name());
                for way in Way::ALL {
                    let cell = format!(
                        "{:.2} ({:.2})",
                        self.time(size, busy, way, 50),
                        self.time(size, busy, way, 95)
                    );
                    let _ = write!(w, "{cell:>18}");
                }
                let _ = writeln!(w);
            }
            let _ = writeln!(w, "Of that, the card's own work:");
            for size in Size::ALL {
                let _ = write!(w, "{:10}", size.name());
                for way in Way::ALL {
                    let cell = format!(
                        "{:.2} ({:.2})",
                        self.gpu(size, busy, way, 50),
                        self.gpu(size, busy, way, 95)
                    );
                    let _ = write!(w, "{cell:>18}");
                }
                let _ = writeln!(w);
            }
        }
        let _ = writeln!(w, "\nSpeed the game keeps, in % of its speed alone");
        for size in Size::ALL {
            let _ = write!(w, "{:10}", size.name());
            for way in Way::ALL {
                let _ = write!(w, "{:>18}", format!("{:.1}", self.kept(size, way)));
            }
            let _ = writeln!(w);
        }
        let idle = |way| self.time(Size::FourKHdr, false, way, 50);
        let _ = writeln!(
            w,
            "\nIn plain words\n- With nothing else running, a 4K HDR picture takes {:.1} ms on the compute queue, {:.1} ms on the copy engine and {:.1} ms on the 3D queue.",
            idle(Way::Compute),
            idle(Way::Copy),
            idle(Way::ThreeD)
        );
        let busy = |way| self.time(Size::FourKHdr, true, way, 95);
        let _ = writeln!(
            w,
            "- Beside a heavy game, the slowest 4K HDR pictures take {:.1} ms on the compute queue, {:.1} ms on the copy engine and {:.1} ms on the 3D queue.",
            busy(Way::Compute),
            busy(Way::Copy),
            busy(Way::ThreeD)
        );
        let verdict = self.verdict();
        let _ = writeln!(w, "- {}", verdict.sentence());
        out
    }

    /// One line with every figure, to paste into an answer. Nothing in it names a person or a PC.
    pub fn line(&self) -> String {
        let mut out = format!("copytest2 | {}", self.pc);
        for busy in [false, true] {
            let _ = write!(out, " | {}", if busy { "busy" } else { "idle" });
            for size in Size::ALL {
                let _ = write!(out, " {}", size.megabytes());
                for way in Way::ALL {
                    let _ = write!(
                        out,
                        " {:.2}/{:.2}/{:.2}",
                        self.time(size, busy, way, 50),
                        self.time(size, busy, way, 95),
                        self.gpu(size, busy, way, 50)
                    );
                }
            }
        }
        let _ = write!(out, " | game");
        for size in Size::ALL {
            for way in Way::ALL {
                let _ = write!(out, " {:.1}", self.kept(size, way));
            }
        }
        let _ = write!(out, " | {}", self.verdict().word());
        out
    }
}
impl Verdict {
    fn sentence(self) -> &'static str {
        if self.helps() {
            "Result: on this graphics card the compute queue would help. It is clearly faster than the copy engine and stays fast beside a game."
        } else if !self.faster {
            "Result: on this graphics card the compute queue would not help. It is not clearly faster than the copy engine."
        } else if !self.no_slower_than_today {
            "Result: mixed. The compute queue is faster than the copy engine, but slower than the 3D queue that Rubylight uses normally."
        } else if !self.keeps_the_gain {
            "Result: mixed. The compute queue is faster with nothing else running, but it has to wait for a heavy game."
        } else {
            "Result: mixed. The compute queue is faster, but a heavy game loses speed beside it."
        }
    }
}

#[cfg(test)]
mod tests;
