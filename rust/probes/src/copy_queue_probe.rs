//! Copy test: which part of this graphics card copies a virtual display's pictures best, with
//! nothing else running and beside a heavy game? It compares a D3D12 copy, compute and 3D queue
//! and D3D11, for the pictures of a 1440p, a 4K and a 4K HDR display at 120 a second.
//!
//! For a double click: it needs no administrator rights, no display driver and no Rubylight,
//! changes nothing on the PC, takes a minute and a half and says its result in plain
//! words and in one line to paste. Issues #256 and #370 are why it exists. Not packaged.
//!
//! usage: copy_queue_probe [--seconds PER_STEP] [--gpu NUMBER] [--no-wait] [--study | --cost]
//!
//! `--study` compares ways to copy on the compute queue instead (`gpu::study`).
//! `--cost` finds what each way takes from the game for one picture: a slow copy leaves time for
//! fewer pictures, so the game's speed alone flatters it.
#[cfg(windows)]
#[path = "support/game_load.rs"]
mod game_load;
#[cfg(windows)]
#[path = "copy_queue_probe/gpu.rs"]
mod gpu;
#[cfg(windows)]
#[path = "support/hlsl.rs"]
mod hlsl;
#[cfg_attr(not(windows), allow(dead_code))]
#[path = "copy_queue_probe/verdict.rs"]
mod verdict;

#[cfg(not(windows))]
fn main() {
    eprintln!("This probe requires Windows.");
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows_main::main()
}

#[cfg(windows)]
mod windows_main {
    use super::{
        game_load, gpu,
        verdict::{Report, Row, Size, Way},
    };
    use anyhow::{Context, Result, ensure};
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Child, Command, ExitCode, Stdio},
        sync::{Arc, Mutex, PoisonError},
        time::{Duration, Instant},
    };

    /// What `gpu_load SECONDS 1000 0 200` draws, the load of every measurement in this repository.
    const GAME: game_load::Load = game_load::Load {
        iterations: 1000,
        fps: None,
        draws: 200,
    };
    /// The load ends by itself, even if this window is closed the hard way.
    const LOAD_AT_MOST: Duration = Duration::from_secs(300);

    struct Options {
        seconds: f64,
        gpu: usize,
        wait: bool,
        load: bool,
        study: bool,
        cost: bool,
    }
    impl Options {
        fn read(mut args: impl Iterator<Item = String>) -> Result<Self> {
            let mut out = Self {
                seconds: 1.,
                gpu: 0,
                wait: true,
                load: false,
                study: false,
                cost: false,
            };
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--seconds" => out.seconds = args.next().context("--seconds")?.parse()?,
                    "--gpu" => out.gpu = args.next().context("--gpu")?.parse()?,
                    "--no-wait" => out.wait = false,
                    "--load" => out.load = true,
                    "--study" => out.study = true,
                    "--cost" => out.cost = true,
                    other => anyhow::bail!("unknown option {other}"),
                }
            }
            ensure!((1. ..=6.).contains(&out.seconds), "--seconds takes 1 to 6");
            Ok(out)
        }
    }

    pub(super) fn main() -> ExitCode {
        let options = match Options::read(std::env::args().skip(1)) {
            Ok(options) => options,
            Err(error) => {
                eprintln!("{error:#}");
                return ExitCode::from(2);
            }
        };
        if options.load {
            return load(options.gpu);
        }
        if options.study || options.cost {
            let run = if options.cost { cost } else { study };
            return match run(&options) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("the study stopped: {error:#}");
                    ExitCode::from(1)
                }
            };
        }
        let mut step = "the start".to_owned();
        let mut pc = "unknown card".to_owned();
        let code = match test(&options, &mut step, &mut pc) {
            Ok(report) => {
                println!("{}", report.words());
                finish(&report.line());
                ExitCode::SUCCESS
            }
            Err(error) => {
                println!("\nThe test stopped during {step}: {error:#}");
                println!("That is a result, too.");
                finish(&format!(
                    "copytest1 | {pc} | stopped during {step}: {error:#}"
                ));
                ExitCode::from(1)
            }
        };
        if options.wait {
            println!("\nPress Enter to close this window.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        code
    }

    /// Every variant idle and beside the load, once forwards and once backwards.
    fn study(options: &Options) -> Result<()> {
        use super::verdict::percentile;
        use gpu::study::{Study, Variant};
        let cards = gpu::cards()?;
        let card = cards.get(options.gpu).context("no such graphics card")?;
        println!("{} {}, driver {}", card.name, card.ids, card.driver);
        let mut bench = gpu::Bench::new(card)?;
        let study = Study::new(&bench)?;
        let time = Duration::from_secs_f64(options.seconds);
        println!("ms, p50/p95: copy until heard of | copy, card's clock | the pass that reads it");
        for busy in [false, true] {
            let game = busy.then(|| Game::start(options.gpu)).transpose()?;
            for size in [Size::FourK, Size::FourKHdr] {
                let order = Variant::ALL.iter().chain(Variant::ALL.iter().rev());
                for (index, &variant) in order.enumerate() {
                    let began = Instant::now();
                    let figures = study.run(&mut bench, size, variant, true, time)?;
                    let turn = 1 + index / Variant::ALL.len();
                    let place = if busy { "full" } else { "idle" };
                    print!("{place} {:7} {variant:?} {turn}: ", size.name());
                    let Some(figures) = figures else {
                        println!("refused");
                        continue;
                    };
                    for times in [&figures.wait, &figures.copy, &figures.read] {
                        print!(
                            "{:.3}/{:.3} | ",
                            percentile(times, 50),
                            percentile(times, 95)
                        );
                    }
                    println!(
                        "{}",
                        game.as_ref()
                            .and_then(|game| game.speed(began))
                            .map_or(String::new(), |fps| format!("load {fps:.1}"))
                    );
                }
            }
        }
        Ok(())
    }

    /// What a picture costs a game that uses the whole card, for every way to copy it: three times
    /// forwards and three times backwards, at 60 pictures a second.
    fn cost(options: &Options) -> Result<()> {
        use super::verdict::percentile;
        use gpu::study::{Study, Variant};
        #[derive(Clone, Copy)]
        enum Step {
            /// The game alone, without the display's pictures.
            Alone,
            /// The pictures are drawn and not copied.
            Drawn,
            Way(Way),
            Variant(Variant),
        }
        const STEPS: [(&str, Step); 9] = [
            ("alone", Step::Alone),
            ("drawn only", Step::Drawn),
            ("D3D11", Step::Way(Way::ThreeD)),
            ("copy engine", Step::Way(Way::Copy)),
            ("compute", Step::Variant(Variant::Driver)),
            ("compute, normal", Step::Variant(Variant::NormalPriority)),
            ("compute, in turns", Step::Variant(Variant::OneAtATime)),
            ("in turns, normal", Step::Variant(Variant::OneAtATimeNormal)),
            ("compute, own shader", Step::Variant(Variant::Shader)),
        ];
        let cards = gpu::cards()?;
        let card = cards.get(options.gpu).context("no such graphics card")?;
        println!("{} {}, driver {}", card.name, card.ids, card.driver);
        let mut bench = gpu::Bench::new(card)?;
        let study = Study::new(&bench)?;
        let time = Duration::from_secs_f64(options.seconds);
        bench.rate = 60;
        println!(
            "the game's pictures a second | the display's | ms of the game's time for each | card's copy ms, p50 / p95"
        );
        for size in [Size::FullHd, Size::Qhd, Size::FourKHdr] {
            // A load of its own for every table: it ends by itself after a while.
            let game = Game::start(options.gpu)?;
            let mut sums = [(0., 0.); STEPS.len()];
            let mut copies = [const { vec![] }; STEPS.len()];
            const ROUNDS: usize = 6;
            for round in 0..ROUNDS {
                for index in 0..STEPS.len() {
                    let index = if round % 2 == 0 {
                        index
                    } else {
                        STEPS.len() - 1 - index
                    };
                    bench.pictures = 0;
                    let began = Instant::now();
                    let gpu = |took: Vec<gpu::Took>| took.into_iter().filter_map(|one| one.gpu);
                    match STEPS[index].1 {
                        Step::Alone => std::thread::sleep(time),
                        Step::Drawn => drop(bench.run(size, None, time)?),
                        Step::Way(way) => {
                            copies[index].extend(gpu(bench.run(size, Some(way), time)?));
                        }
                        Step::Variant(one) => {
                            let figures = study.run(&mut bench, size, one, false, time)?;
                            copies[index].extend(figures.into_iter().flat_map(|one| one.copy));
                        }
                    }
                    let took = began.elapsed().as_secs_f64();
                    let speed = game.speed(began).context("the load stopped")?;
                    sums[index].0 += speed / ROUNDS as f64;
                    sums[index].1 += f64::from(bench.pictures) / took / ROUNDS as f64;
                }
            }
            println!("{}, 60 a second at most", size.name());
            let alone = sums[0].0;
            for (((name, _), (speed, pictures)), copies) in STEPS.iter().zip(sums).zip(&copies) {
                let each = (1. - speed / alone) * 1000. / pictures;
                println!(
                    "  {name:20} {speed:7.2} ({:5.1} %) | {pictures:5.1} | {} | {:.3} / {:.3}",
                    speed / alone * 100.,
                    if pictures > 0. {
                        format!("{each:.2}")
                    } else {
                        "-".into()
                    },
                    percentile(copies, 50),
                    percentile(copies, 95)
                );
            }
        }
        Ok(())
    }

    /// The line to paste, in the window and in a file beside the program.
    fn finish(line: &str) {
        let line = line.replace(['\r', '\n'], " ");
        println!("\nPlease copy this line and paste it into your answer:\n\n{line}\n");
        let file = std::env::current_exe().map(|path| path.with_file_name("copy-test-result.txt"));
        if file.is_ok_and(|file| std::fs::write(file, format!("{line}\r\n")).is_ok()) {
            println!("It is also in the file copy-test-result.txt beside this program.");
        }
    }

    /// The game-like load, as a process of its own: a line for every picture it has drawn.
    fn load(gpu: usize) -> ExitCode {
        let run = || -> Result<()> {
            let cards = gpu::cards()?;
            let adapter = windows::core::Interface::cast(
                &cards.get(gpu).context("no such graphics card")?.adapter,
            )?;
            let mut out = std::io::stdout();
            game_load::run(Some(&adapter), LOAD_AT_MOST, &GAME, |_| {
                writeln!(out).and_then(|()| out.flush()).is_ok()
            })
        };
        match run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("the load ended: {error:#}");
                ExitCode::from(1)
            }
        }
    }

    /// The running load, and when each of its pictures was done.
    struct Game {
        child: Child,
        pictures: Arc<Mutex<Vec<Instant>>>,
    }
    impl Game {
        fn start(gpu: usize) -> Result<Self> {
            let mut child = Command::new(std::env::current_exe()?)
                .args(["--load", "--gpu", &gpu.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?;
            let lines = BufReader::new(child.stdout.take().context("no output of the load")?);
            let pictures = Arc::new(Mutex::new(vec![]));
            let game = Self {
                child,
                pictures: pictures.clone(),
            };
            std::thread::spawn(move || {
                for _ in lines.lines().map_while(Result::ok) {
                    pictures
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(Instant::now());
                }
            });
            // Its first second is the shaders' and the clocks'.
            std::thread::sleep(Duration::from_millis(1500));
            ensure!(
                game.speed(Instant::now() - Duration::from_millis(500))
                    .is_some(),
                "the load did not start"
            );
            Ok(game)
        }
        /// Pictures a second since `from`.
        fn speed(&self, from: Instant) -> Option<f64> {
            let pictures = self.pictures.lock().unwrap_or_else(PoisonError::into_inner);
            let since = &pictures[pictures.partition_point(|&at| at < from)..];
            let time = since.last()?.duration_since(*since.first()?).as_secs_f64();
            (time > 0.).then(|| (since.len() - 1) as f64 / time)
        }
    }
    impl Drop for Game {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn windows_build() -> String {
        use windows::{
            Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            core::w,
        };
        let mut text = [0u16; 32];
        let mut bytes = std::mem::size_of_val(&text) as u32;
        // SAFETY: the buffer and its size are live locals, and the size is passed in bytes.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                w!("CurrentBuildNumber"),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if read.is_err() {
            return "unknown".into();
        }
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end])
    }

    fn test(options: &Options, step: &mut String, pc: &mut String) -> Result<Report> {
        println!("Copy test for Rubylight's virtual display");
        println!("Please close games and videos. Your screen may stutter in the second half.");
        println!("The test changes nothing on this PC and sends nothing.\n");
        let cards = gpu::cards()?;
        for (index, card) in cards.iter().enumerate() {
            let chosen = if index == options.gpu {
                "tested"
            } else {
                "not tested"
            };
            println!("Graphics card {index}: {} ({chosen})", card.name);
        }
        let card = cards.get(options.gpu).context("no such graphics card")?;
        *pc = format!(
            "{} {}, driver {}, Windows {}",
            card.name,
            card.ids,
            card.driver,
            windows_build()
        );
        let mut bench = gpu::Bench::new(card)?;
        println!("Flags of a shared picture: {:#x}", bench.source_flags()?);
        let time = Duration::from_secs_f64(options.seconds);
        // Everything once forwards and once backwards, so that a card that warms up or slows
        // down on the way does so for every queue.
        let idle: Vec<Option<Way>> = Way::ALL.map(Some).to_vec();
        let busy: Vec<Option<Way>> = std::iter::once(None).chain(idle.clone()).collect();
        let steps = 2 * Size::ALL.len() * (idle.len() + busy.len());
        println!(
            "About {:.0} seconds.\n",
            steps as f64 * options.seconds + 5.
        );
        let mut rows: Vec<Row> = vec![];
        let mut done = 0;
        for (beside_game, ways) in [(false, idle), (true, busy)] {
            let game = if beside_game {
                *step = "the start of the load".into();
                Some(Game::start(options.gpu)?)
            } else {
                None
            };
            for size in Size::ALL {
                for way in ways.iter().chain(ways.iter().rev()).copied() {
                    *step = format!(
                        "{}, {}, {}",
                        if beside_game { "beside a game" } else { "idle" },
                        size.name(),
                        way.map_or("no copies", Way::name)
                    );
                    done += 1;
                    print!("\r{done:3} of {steps}: {step:50}");
                    let _ = std::io::stdout().flush();
                    let began = Instant::now();
                    let took = bench.run(size, way, time)?;
                    let times: Vec<f64> = took.iter().map(|one| one.wait).collect();
                    let gpu: Vec<f64> = took.iter().filter_map(|one| one.gpu).collect();
                    let load = match &game {
                        Some(game) => Some(game.speed(began).context("the load stopped")?),
                        None => None,
                    };
                    match rows
                        .iter_mut()
                        .find(|row| (row.size, row.busy, row.way) == (size, beside_game, way))
                    {
                        // The second half of this row.
                        Some(row) => {
                            row.times.extend(times);
                            row.gpu.extend(gpu);
                            row.load = row.load.zip(load).map(|(a, b)| (a + b) / 2.);
                        }
                        None => rows.push(Row {
                            size,
                            busy: beside_game,
                            way,
                            times,
                            gpu,
                            load,
                        }),
                    }
                }
            }
        }
        println!("\r{:70}", "");
        Ok(Report {
            pc: pc.clone(),
            rows,
        })
    }
}
