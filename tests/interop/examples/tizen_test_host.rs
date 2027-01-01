//! Loopback Rubylight host test server for Tizen WebAssembly pairing and
//! connection integration tests. Runs only when explicitly built via
//! `cargo run -p rubylight-interop --example tizen_test_host`.

use std::io::{self, BufRead, Write};
use std::time::Duration;

use butterpollo_gamestream::reconnect_harness::Harness;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let pin = std::env::var("NIGHTJAR_TEST_PIN").unwrap_or_else(|_| "4321".to_owned());
    let harness = Harness::new(15_000, 0).await?;

    // Auto-approve any incoming pairing request with the configured test PIN.
    let host_for_pin = harness.h.clone();
    let pin_copy = pin.clone();
    let pin_task = tokio::spawn(async move {
        loop {
            let pending = {
                let mut map = host_for_pin.pins.lock().unwrap();
                let key = map.keys().next().cloned();
                key.and_then(|k| map.remove(&k))
            };
            if let Some(entry) = pending {
                // Grant full standard client permissions (`None` uses default paired perms).
                let _ = entry
                    .sender
                    .send((pin_copy.clone(), "Samsung TV".to_owned(), None, None, None));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    let app_id = harness
        .h
        .apps
        .read()
        .unwrap()
        .first()
        .map(|a| a.id())
        .unwrap_or(0);

    let ready = serde_json::json!({
        "httpPort": harness.ports.http,
        "httpsPort": harness.ports.https,
        "rtspPort": harness.ports.rtsp,
        "pin": pin,
        "appId": app_id,
    });
    println!("READY:{ready}");
    io::stdout().flush()?;

    // Stay alive until the parent test closes stdin.
    let _ = tokio::task::spawn_blocking(|| {
        let stdin = io::stdin();
        let mut line = String::new();
        let _ = stdin.lock().read_line(&mut line);
    })
    .await;

    pin_task.abort();
    drop(harness);
    Ok(())
}
