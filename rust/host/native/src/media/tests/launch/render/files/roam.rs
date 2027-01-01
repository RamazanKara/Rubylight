//! Change the host-visible source without a callback. Neither endpoint
//! learns of the outage through an ICMP error or a QUIC close.
use super::*;
use std::net::SocketAddr;
use tokio::net::UdpSocket;

#[derive(Default)]
struct Line {
    generation: Arc<AtomicUsize>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Line {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Line {
    fn listen(&mut self, host: SocketAddr) -> u16 {
        let local = super::super::super::socket();
        local.set_nonblocking(true).unwrap();
        let port = local.local_addr().unwrap().port();
        let local = Arc::new(UdpSocket::from_std(local).unwrap());
        let generation = self.generation.clone();
        self.task = Some(tokio::spawn(async move {
            let mut mappings = std::collections::HashMap::new();
            let mut replies = tokio::task::JoinSet::new();
            let mut data = [0; 65536];
            loop {
                let (n, client) = local.recv_from(&mut data).await.unwrap();
                let path = generation.load(Ordering::Acquire);
                if path == usize::MAX {
                    continue;
                }
                let upstream = match mappings.entry((path, client)) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let socket = Arc::new(
                            UdpSocket::bind(if path == 0 {
                                "127.0.0.1:0"
                            } else {
                                "127.0.0.2:0"
                            })
                            .await
                            .unwrap(),
                        );
                        socket.connect(host).await.unwrap();
                        let (rx, tx, current) = (socket.clone(), local.clone(), generation.clone());
                        replies.spawn(async move {
                            let mut packet = vec![0; 65536];
                            while let Ok(n) = rx.recv(&mut packet).await {
                                if path == current.load(Ordering::Acquire) {
                                    let _ = tx.send_to(&packet[..n], client).await;
                                }
                            }
                        });
                        e.insert(socket)
                    }
                };
                let _ = upstream.send(&data[..n]).await;
            }
        }));
        port
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_stream_roam_on_silent_address_and_port_change() {
    let fixture = Fixture::new();
    let mut line = Line::default();
    let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    for path in 1..=2 {
        line.generation.store(path, Ordering::Release);
        let video = run.out.video.load(Ordering::Relaxed);
        let audio = run.out.audio.load(Ordering::Relaxed);
        until(
            "both sockets moved in place",
            Duration::from_secs(3),
            || {
                run.out.video.load(Ordering::Relaxed) > video + 10
                    && run.out.audio.load(Ordering::Relaxed) > audio + 10
            },
        )
        .await;
        assert_eq!(play.answer().attachment, old);
        assert!(run.link.live());
    }
    run.stop().await;
}
