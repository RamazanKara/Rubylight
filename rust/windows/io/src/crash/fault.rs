//! Reads back, at the next start, where an earlier host died: the crash reporter's minidump names
//! the module and the place in it, and nothing but the dump survives the process.

use std::{
    fmt,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// What the crash reporter left of one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// No dump: the process was ended, the power went, or the fault bypassed the reporter.
    NoReport,
    /// A panic of its own, or the dump doesn't say where it crashed.
    Unknown,
    /// The file name of the module whose code failed, such as `nvEncodeAPI64.dll`, then those of
    /// the modules that had called it, nearest first, up to the program itself. Read off the
    /// stack without unwinding it, so a value left there by an earlier call can name one too many.
    Modules(Vec<String>),
}

/// The crash of process `pid` reported at `since_ms` (Unix time) or later in the profile
/// `directory`. A process ID is used again, so an older dump is another process's.
pub fn fault(directory: &Path, pid: u32, since_ms: u64) -> Fault {
    let Some(newest) = dumps(&directory.join("crashes"))
        .into_iter()
        .rfind(|dump| dump.pid == pid && dump.stamp >= since_ms)
    else {
        return Fault::NoReport;
    };
    newest
        .read()
        .and_then(|crash| crash.exception)
        .map(Exception::modules)
        .filter(|modules| !modules.is_empty())
        .map_or(Fault::Unknown, Fault::Modules)
}

/// `butterpollo.<pid>.<stamp>.dmp`, as the crash reporter names what process `pid` left at `stamp`
/// (Unix time in milliseconds).
pub(super) struct Dump {
    pub(super) stamp: u64,
    pub(super) pid: u32,
    pub(super) path: PathBuf,
}
impl Dump {
    fn of(path: PathBuf) -> Option<Self> {
        let (pid, stamp) = path
            .file_name()?
            .to_str()?
            .strip_prefix("butterpollo.")?
            .strip_suffix(".dmp")?
            .split_once('.')?;
        Some(Self {
            stamp: stamp.parse().ok()?,
            pid: pid.parse().ok()?,
            path,
        })
    }
    pub(super) fn name(&self) -> String {
        format!("butterpollo.{}.{}.dmp", self.pid, self.stamp)
    }
    /// `None`: cut short, damaged or not to be opened. However large the file is, or claims to
    /// be, a few megabytes of it are read at most.
    pub(super) fn read(&self) -> Option<Crash> {
        crash(&mut File::open(&self.path).ok()?)
    }
}

/// The dumps in the folder `crashes`, oldest first.
pub(super) fn dumps(crashes: &Path) -> Vec<Dump> {
    let mut dumps: Vec<_> = std::fs::read_dir(crashes)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Dump::of(entry.path()))
        .collect();
    dumps.sort_by(|a, b| (a.stamp, &a.path).cmp(&(b.stamp, &b.path)));
    dumps
}

/// What a dump tells of how its process ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Crash {
    /// The version of the program.
    pub(super) version: Option<String>,
    /// `None` after a panic of the program's own: Windows saw no exception.
    pub(super) exception: Option<Exception>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Exception {
    /// Such as 0xC0000005, an access violation.
    pub(super) code: u32,
    pub(super) address: u64,
    /// Where `address` is. `None` if it is in no module, as after a call through a bad pointer.
    pub(super) place: Option<Place>,
    /// Who had called it, nearest first and as sure as in [`Fault::Modules`]: one place in each
    /// module, the last in the program itself. Nobody for a fault in the program's own code.
    pub(super) callers: Vec<Place>,
}
impl Exception {
    /// The names for [`Fault::Modules`].
    fn modules(self) -> Vec<String> {
        let callers = self.callers.into_iter().filter(|caller| !caller.program);
        self.place
            .into_iter()
            .chain(callers)
            .map(|place| place.module)
            .collect()
    }
}

/// A place in a module's code.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The module's file name, without its folder.
    pub(super) module: String,
    pub(super) version: Option<String>,
    /// How far from the module's beginning: the same at every start, unlike the address.
    pub(super) offset: u64,
    /// The module is the program itself.
    program: bool,
}
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{:#x}", self.module, self.offset)
    }
}

const THREAD_LIST_STREAM: u32 = 3;
const MODULE_LIST_STREAM: u32 = 4;
const EXCEPTION_STREAM: u32 = 6;
/// `MINIDUMP_THREAD` and `MINIDUMP_MODULE` (minidumpapiset.h, packed to 4 bytes).
const THREAD_SIZE: usize = 48;
const MODULE_SIZE: usize = 108;
/// More than any dump holds; a damaged count must not ask for gigabytes.
const MOST: u32 = 4096;
/// How much of the stack is searched for callers, how many are named, and how much of a name is
/// kept: all of it goes into one line of the log.
const STACK: u32 = 256 * 1024;
const CALLERS: usize = 32;
const NAME: usize = 64;

fn crash<R: Read + Seek>(dump: &mut R) -> Option<Crash> {
    let header = read(dump, 0, 16)?;
    if &header[..4] != b"MDMP" {
        return None;
    }
    let streams = u32_at(&header, 8)?.min(MOST);
    let directory = read(dump, u32_at(&header, 12)?, streams as usize * 12)?;
    let stream = |wanted: u32| {
        entries::<12>(&directory)
            .find(|entry| u32_at(*entry, 0) == Some(wanted))
            .and_then(|entry| u32_at(entry, 8))
    };
    let list = stream(MODULE_LIST_STREAM)?;
    let count = u32_at(&read(dump, list, 4)?, 0)?.min(MOST);
    let list = read(dump, list.checked_add(4)?, count as usize * MODULE_SIZE)?;
    let modules: Vec<_> = entries::<MODULE_SIZE>(&list).collect();
    let version = modules
        .get(PROGRAM)
        .and_then(|program| file_version(*program));
    let Some(exception) = stream(EXCEPTION_STREAM) else {
        return Some(Crash {
            version,
            exception: None,
        });
    };
    // ThreadId and its alignment, EXCEPTION_RECORD64 (152 bytes) with the code at 0 and the
    // address at 16, then where the thread's CONTEXT is.
    let exception = read(dump, exception, 8 + 152 + 8)?;
    let code = u32_at(&exception, 8)?;
    let address = u64_at(&exception, 8 + 16)?;
    // The module `address` is in, and how far.
    let within = |address: u64| {
        modules.iter().enumerate().find_map(|(index, module)| {
            let offset = address.checked_sub(u64_at(*module, 0)?)?;
            (offset < u64::from(u32_at(*module, 8)?)).then_some((index, offset))
        })
    };
    // In no module after a call through a bad pointer: its caller is the first on the stack.
    let at = within(address);
    let mut found = Vec::from_iter(at);
    if let Some(stack) = stream(THREAD_LIST_STREAM)
        .and_then(|threads| stack(dump, threads, &exception))
        .filter(|_| at.is_none_or(|(module, _)| module != PROGRAM))
    {
        for value in entries::<8>(&stack).map(|value| u64::from_le_bytes(*value)) {
            let Some(place) = within(value) else { continue };
            if found.iter().all(|(module, _)| *module != place.0) {
                found.push(place);
            }
            if place.0 == PROGRAM || found.len() == CALLERS {
                break;
            }
        }
    }
    let mut places = Vec::with_capacity(found.len());
    for (index, offset) in found {
        let module = modules[index];
        places.push(Place {
            module: name(dump, u32_at(module, 20)?)?,
            version: file_version(module),
            offset,
            program: index == PROGRAM,
        });
    }
    let callers = places.split_off(usize::from(at.is_some()));
    Some(Crash {
        version,
        exception: Some(Exception {
            code,
            address,
            place: places.pop(),
            callers,
        }),
    })
}

/// Windows lists the program itself as the first of its modules.
const PROGRAM: usize = 0;

/// The failed thread's stack from where it stood at the fault.
fn stack<R: Read + Seek>(dump: &mut R, threads: u32, exception: &[u8]) -> Option<Vec<u8>> {
    // `CONTEXT::Rsp`. The dump's own idea of the stack can begin in the crash reporter's call.
    let context = u32_at(exception, 8 + 152 + 4)?;
    let top = u64_at(&read(dump, context.checked_add(0x98)?, 8)?, 0)?;
    let count = u32_at(&read(dump, threads, 4)?, 0)?.min(MOST);
    let threads = read(dump, threads.checked_add(4)?, count as usize * THREAD_SIZE)?;
    let thread = entries::<THREAD_SIZE>(&threads)
        .find(|thread| u32_at(*thread, 0) == u32_at(exception, 0))?;
    let (start, size, at) = (
        u64_at(thread, 24)?,
        u32_at(thread, 32)?,
        u32_at(thread, 36)?,
    );
    let skip = u32::try_from(top.checked_sub(start)?).ok()?;
    let size = size.checked_sub(skip)?.min(STACK);
    read(dump, at.checked_add(skip)?, size as usize)
}

/// The file version in a module's `VS_FIXEDFILEINFO`. A last number of 0 is left out: a support
/// file would hide `8.1.0.0` as an address.
fn file_version(module: &[u8]) -> Option<String> {
    if u32_at(module, 24)? != 0xfeef_04bd {
        return None;
    }
    let (high, low) = (u32_at(module, 32)?, u32_at(module, 36)?);
    let [a, b, c] = [high >> 16, high & 0xffff, low >> 16];
    Some(match low & 0xffff {
        0 => format!("{a}.{b}.{c}"),
        d => format!("{a}.{b}.{c}.{d}"),
    })
}

fn name<R: Read + Seek>(dump: &mut R, at: u32) -> Option<String> {
    let length = u32_at(&read(dump, at, 4)?, 0)?.min(64 * 1024);
    let path = read(dump, at.checked_add(4)?, length as usize)?;
    let path = String::from_utf16_lossy(
        &entries::<2>(&path)
            .map(|unit| u16::from_le_bytes(*unit))
            .collect::<Vec<_>>(),
    );
    path.rsplit(['\\', '/'])
        .next()
        .filter(|name| !name.is_empty())
        .map(|name| name.chars().take(NAME).collect())
}

fn entries<const N: usize>(bytes: &[u8]) -> impl Iterator<Item = &[u8; N]> {
    bytes.as_chunks::<N>().0.iter()
}
fn read<R: Read + Seek>(dump: &mut R, at: u32, length: usize) -> Option<Vec<u8>> {
    dump.seek(SeekFrom::Start(at.into())).ok()?;
    let mut bytes = vec![0; length];
    dump.read_exact(&mut bytes).ok()?;
    Some(bytes)
}
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Cursor;

    const PATHS: [&str; 4] = [
        r"C:\Rubylight\butterpollo.exe",
        r"C:\Windows\nvEncodeAPI64.dll",
        r"C:\Windows\nvwgf2umx.dll",
        r"C:\Windows\ntdll.dll",
    ];
    fn paths() -> Vec<String> {
        PATHS.map(str::to_owned).into()
    }
    /// Where the module `index` of [`PATHS`] is loaded, 0x1000 bytes each.
    pub(in crate::crash) fn base(index: u64) -> u64 {
        0x1_0000 * (index + 1)
    }

    /// A dump of thread 5 with an access violation at `address`. Its stack begins with a value of
    /// the crash reporter's own call and goes on with `stack` from where the fault happened.
    fn dump(address: u64, stack: &[u64]) -> Vec<u8> {
        dump_with(&paths(), address, stack)
    }
    /// [`dump`] with the modules `paths`: the program's version is 8.1.0.0, the others' is
    /// 32.0.15.9174.
    pub(in crate::crash) fn dump_with(paths: &[String], address: u64, stack: &[u64]) -> Vec<u8> {
        const STACK_AT: u64 = 0x9000;
        let exception = 32 + 3 * 12;
        let context = exception + 8 + 152 + 8;
        let threads = context + 0x98 + 8;
        let memory = threads + 4 + 2 * THREAD_SIZE as u32;
        let list = memory + 8 * (stack.len() as u32 + 1);
        let mut name = list + 4 + (paths.len() * MODULE_SIZE) as u32;
        let mut out = b"MDMP".to_vec();
        let mut put = |bytes: &[u8]| out.extend_from_slice(bytes);
        for value in [0u32, 3, 32, 0, 0, 0, 0] {
            put(&value.to_le_bytes());
        }
        for (kind, at) in [
            (THREAD_LIST_STREAM, threads),
            (EXCEPTION_STREAM, exception),
            (MODULE_LIST_STREAM, list),
        ] {
            for value in [kind, 0, at] {
                put(&value.to_le_bytes());
            }
        }
        put(&5u64.to_le_bytes());
        put(&0xc000_0005_u64.to_le_bytes());
        put(&[0; 8]);
        put(&address.to_le_bytes());
        put(&[0; 152 - 24]);
        for value in [0, context] {
            put(&value.to_le_bytes());
        }
        put(&[0; 0x98]);
        put(&(STACK_AT + 8).to_le_bytes());
        put(&2u32.to_le_bytes());
        for thread in [4u32, 5] {
            put(&thread.to_le_bytes());
            put(&[0; 20]);
            put(&STACK_AT.to_le_bytes());
            put(&(8 * (stack.len() as u32 + 1)).to_le_bytes());
            put(&memory.to_le_bytes());
            put(&[0; 8]);
        }
        put(&base(0).to_le_bytes());
        for value in stack {
            put(&value.to_le_bytes());
        }
        put(&(paths.len() as u32).to_le_bytes());
        for (index, path) in paths.iter().enumerate() {
            put(&base(index as u64).to_le_bytes());
            put(&0x1000u32.to_le_bytes());
            put(&[0; 8]);
            put(&name.to_le_bytes());
            let version = if index == 0 {
                [(8 << 16) | 1, 0]
            } else {
                [32 << 16, (15 << 16) | 9174]
            };
            for value in [0xfeef_04bd, 1 << 16].into_iter().chain(version) {
                put(&u32::to_le_bytes(value));
            }
            put(&[0; MODULE_SIZE - 40]);
            name += 4 + path.len() as u32 * 2;
        }
        for path in paths {
            put(&(path.len() as u32 * 2).to_le_bytes());
            for unit in path.encode_utf16() {
                put(&unit.to_le_bytes());
            }
        }
        out
    }
    fn read(dump: &[u8]) -> Option<Crash> {
        crash(&mut Cursor::new(dump))
    }
    fn modules(dump: &[u8]) -> Option<Vec<String>> {
        let modules = read(dump)?.exception?.modules();
        (!modules.is_empty()).then_some(modules)
    }
    fn of(address: u64, stack: &[u64]) -> Option<Vec<String>> {
        modules(&dump(address, stack))
    }

    #[test]
    fn a_dump_names_the_module_whose_code_failed() {
        assert_eq!(of(base(1) + 0xd17, &[]).unwrap(), ["nvEncodeAPI64.dll"]);
        // The program's own fault has no callers of interest.
        assert_eq!(of(base(0), &[base(1)]).unwrap(), ["butterpollo.exe"]);
        // Between, before and after the modules, as after a call through a bad pointer: whoever
        // made it is next on the stack.
        for address in [base(0) + 0x1000, 0, u64::MAX] {
            assert_eq!(of(address, &[base(1)]).unwrap(), ["nvEncodeAPI64.dll"]);
            assert_eq!(of(address, &[base(0), base(1)]), None, "{address:#x}");
            assert_eq!(of(address, &[]), None, "{address:#x}");
        }
        // A dump cut short does not panic, and names nothing it can't.
        let whole = dump(base(1), &[base(3)]);
        for end in 0..whole.len() {
            assert_eq!(read(&whole[..end]), None, "{end}");
        }
    }

    #[test]
    fn the_callers_follow_up_to_the_program_itself() {
        let (own, encoder, direct3d, windows) = (base(0) + 1, base(1) + 1, base(2) + 1, base(3));
        assert_eq!(
            of(windows, &[7, direct3d, windows, direct3d, encoder, own]).unwrap(),
            ["ntdll.dll", "nvwgf2umx.dll", "nvEncodeAPI64.dll"]
        );
        // The program called Direct3D itself; the encoder is an older call's.
        assert_eq!(of(direct3d, &[own, encoder]).unwrap(), ["nvwgf2umx.dll"]);
    }

    #[test]
    fn a_place_is_the_same_at_every_start_and_comes_with_its_version() {
        let crash = read(&dump(
            base(1) + 0xd17,
            &[7, base(2) + 0x20, base(0) + 0x8f0],
        ))
        .unwrap();
        assert_eq!(crash.version.as_deref(), Some("8.1.0"));
        let exception = crash.exception.unwrap();
        assert_eq!(exception.code, 0xc000_0005);
        let place = exception.place.unwrap();
        assert_eq!(place.to_string(), "nvEncodeAPI64.dll+0xd17");
        assert_eq!(place.version.as_deref(), Some("32.0.15.9174"));
        // With where in the program the way to it began.
        let callers: Vec<_> = exception.callers.iter().map(Place::to_string).collect();
        assert_eq!(callers, ["nvwgf2umx.dll+0x20", "butterpollo.exe+0x8f0"]);

        let nowhere = read(&dump(0x10, &[base(0) + 0x8f0])).unwrap();
        let exception = nowhere.exception.unwrap();
        assert_eq!((exception.address, exception.place), (0x10, None));
        assert_eq!(exception.callers[0].to_string(), "butterpollo.exe+0x8f0");
    }

    /// Whatever a damaged dump claims to hold: nothing panics, and little of it is read.
    #[test]
    fn a_damaged_dump_costs_little() {
        struct Counted<'a>(Cursor<&'a [u8]>, usize);
        impl Read for Counted<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                self.1 += bytes.len();
                self.0.read(bytes)
            }
        }
        impl Seek for Counted<'_> {
            fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
                self.0.seek(to)
            }
        }
        // Behind it 16 MB more, so that a wrong length or place finds something to read.
        let mut whole = dump(base(1) + 1, &[base(2), base(3), base(0)]);
        let size = whole.len();
        whole.resize(size + (16 << 20), 0x41);
        for at in (0..size).step_by(4) {
            for value in [0, 1, size as u32, 0x7fff_ffff, u32::MAX] {
                let kept: [u8; 4] = whole[at..at + 4].try_into().unwrap();
                whole[at..at + 4].copy_from_slice(&value.to_le_bytes());
                let mut dump = Counted(Cursor::new(&whole), 0);
                crash(&mut dump);
                assert!(dump.1 < 4 << 20, "{value:#x} at {at}: {} bytes", dump.1);
                whole[at..at + 4].copy_from_slice(&kept);
            }
        }
    }

    #[test]
    fn a_dump_cannot_fill_the_log() {
        let many: Vec<_> = (0..100)
            .map(|n| format!("{n:03}{}", "x".repeat(500)))
            .collect();
        let stack: Vec<_> = (1..100).map(base).collect();
        let found = modules(&dump_with(&many, base(1), &stack)).unwrap();
        assert_eq!(found.len(), CALLERS);
        assert!(found.iter().all(|name| name.len() == NAME));
        assert!(found[0].starts_with("001"));
    }

    #[test]
    fn only_this_processs_dump_since_its_start_counts() {
        let folder = tempfile::tempdir().unwrap();
        let crashes = folder.path().join("crashes");
        assert_eq!(fault(folder.path(), 7, 0), Fault::NoReport);
        std::fs::create_dir_all(&crashes).unwrap();
        std::fs::write(crashes.join("butterpollo.7.500.dmp"), dump(base(1), &[])).unwrap();
        std::fs::write(crashes.join("butterpollo.8.900.dmp"), dump(base(0), &[])).unwrap();
        std::fs::write(crashes.join("butterpollo.7.950.error.txt"), "no").unwrap();
        let driver = Fault::Modules(vec!["nvEncodeAPI64.dll".into()]);
        assert_eq!(fault(folder.path(), 7, 400), driver);
        assert_eq!(fault(folder.path(), 7, 501), Fault::NoReport);
        std::fs::write(crashes.join("butterpollo.7.700.dmp"), "MDMP").unwrap();
        assert_eq!(fault(folder.path(), 7, 400), Fault::Unknown);
    }
}
