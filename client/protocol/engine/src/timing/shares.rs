//! A permanent desktop download and a short-lived system share have different owners.
use super::{Duration, PathBuf, mpsc};
use std::io::Write;

// The last sender disappearing makes the cleanup thread unlink the file.
// No file operation runs on a menu, audio, video or input callback.
pub(super) struct Lease {
    _until_discard: mpsc::Sender<()>,
}
impl Lease {
    pub fn new(path: PathBuf, remaining: u32) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<()>();
        let file = path.clone();
        let cleanup = std::thread::Builder::new()
            .name("timing-share".into())
            .spawn(move || {
                let _ = rx.recv_timeout(Duration::from_millis(u64::from(remaining)));
                let _ = std::fs::remove_file(file);
            });
        if let Err(e) = cleanup {
            let _ = std::fs::remove_file(path);
            return Err(e);
        }
        Ok(Self { _until_discard: tx })
    }
}
pub(super) fn publish(dir: PathBuf, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "stream-timing-{}.zip",
        crate::http::transport::random_uuid()
    ));
    let mut file = std::fs::File::create_new(&path)?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(path)
}

pub(super) fn save(dir: PathBuf, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(&dir)?;
    for index in 0..1000 {
        let path = dir.join(if index == 0 {
            "stream-timing.zip".to_owned()
        } else {
            format!("stream-timing-{index}.zip")
        });
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes).and_then(|_| file.flush()) {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

#[cfg(target_os = "ios")]
pub fn share_directory() -> PathBuf {
    std::env::temp_dir().join("nightjar-timing")
}

#[cfg(target_os = "ios")]
pub fn clean_previous_shares() {
    if let Ok(files) = std::fs::read_dir(share_directory()) {
        for file in files.flatten() {
            if let Some(name) = file.file_name().to_str()
                && name.starts_with("stream-timing-")
                && name.ends_with(".zip")
            {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}
