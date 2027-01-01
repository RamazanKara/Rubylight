//! The Play runtime owns Quinn's socket driver. Keep it polling through
//! retransmissions and the close packet, independently of app teardown.
use super::{Attachment, Connection, Endpoint, change, close, error, method};
use std::time::Duration;
use tokio::{
    runtime::Runtime,
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

pub(super) enum Exit {
    Peer(i32),
    Player(JoinHandle<()>),
}
impl Exit {
    pub fn reason(&self) -> i32 {
        match self {
            Self::Peer(reason) => *reason,
            Self::Player(_) => error::GRACEFUL,
        }
    }
}

pub(super) fn end(
    endpoint: Endpoint,
    connection: Connection,
    attachment: Attachment,
    urgent: impl Send + 'static,
) -> Exit {
    let now = Instant::now();
    Exit::Player(tokio::spawn(async move {
        // Keep URGENT open so its FIN cannot race the request. Issue END
        // once. Only QUIC repeats lost bytes, on this same request stream.
        let request = change(&connection, method::END, serde_json::to_vec(&attachment));
        let _ = timeout_at(now + Duration::from_millis(1500), request).await;
        connection.close(close::DONE);
        drop(urgent);
        let _ = timeout_at(
            now + Duration::from_secs(2) - super::RETURN_ON_STOP,
            endpoint.wait_idle(),
        )
        .await;
    }))
}

/// The caller has already released the file registration and Play state.
/// Give the first flight a chance even if the app exits immediately. Only
/// the endpoint, its driver and the bounded goodbye need survive a slow PC.
pub(super) fn finish(runtime: Runtime, exit: Option<Exit>) {
    if let Some(Exit::Player(mut task)) = exit {
        let pending = runtime
            .block_on(async { timeout(Duration::from_millis(20), &mut task).await.is_err() });
        if pending {
            if let Err(error) = std::thread::Builder::new()
                .name("native-goodbye".into())
                .spawn(move || {
                    let _ = runtime.block_on(task);
                    runtime.shutdown_background();
                })
            {
                eprintln!("nightjar: cannot finish the native goodbye: {error}");
            }
            return;
        }
    }
    runtime.shutdown_background();
}
