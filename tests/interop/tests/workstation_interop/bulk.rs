//! A simulated PC lock detaches Work. A paired file request must have
//! exactly the rights the existing HTTPS handler grants in that state.
use super::{Result, Work, common, until};
use butterpollo_session::native::FILE_DOWNLOAD;
use butterpollo_stream::paired_https;
use nightjar_core::{
    host_page,
    http::{ClientIdentity, HostClient, TransferCancel},
};
use nightjar_policy::connection::Mode;
use std::{net::UdpSocket, sync::Arc, time::Duration};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_locked_pc_matches_paired_https() -> Result<()> {
    let work = Work::new().await?;
    let h = &work.h.h;
    let dir = work.h.directory.join("bulk");
    std::fs::create_dir(&dir)?;
    std::fs::write(dir.join("test"), [7])?;
    {
        let mut cfg = h.config.write().unwrap();
        cfg.values.insert("file_transfer".into(), "enabled".into());
        cfg.values
            .insert("file_transfer_dir".into(), dir.display().to_string());
        drop(cfg);
        h.paired
            .write()
            .unwrap()
            .clients
            .iter_mut()
            .find(|c| c.uuid == "nightjar")
            .unwrap()
            .perm |= FILE_DOWNLOAD;
    }
    work.lock(true, Some(1));
    let download = |client: &HostClient| {
        let mut data = vec![];
        client.download_file("test", 1, &mut data, &mut |_, _| {}, &TransferCancel::new())?;
        anyhow::ensure!(data == [7]);
        Ok::<_, anyhow::Error>(())
    };
    download(&work.client)?;
    let socket = loop {
        let candidate = UdpSocket::bind("127.0.0.1:0")?;
        if candidate.local_addr()?.port() <= u16::MAX - 5 {
            break candidate;
        }
    };
    let port = socket.local_addr()?.port();
    let route = paired_https::router(h.clone(), butterpollo_web::native_api::router());
    let host = butterpollo_native::listen(h.clone(), socket, Arc::new(()), route)?;
    // There is no HTTPS service on this port. A fallback would fail.
    let identity = ClientIdentity::from_pem(
        "interop-device",
        common::TEST_OTHER_CERT_PEM,
        common::TEST_OTHER_KEY_PEM,
    )?;
    let pc = HostClient::new("127.0.0.1", port + 5, Arc::new(identity))?
        .with_https_port(port)
        .with_server_certificate_pem(&h.identity.certificate)?;
    let mut listing = work.client.native_capabilities_with_files()?;
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_CONNECTION.into());
    host_page::visible(
        &pc,
        &work.client.server_info(true)?.capabilities,
        Some(&listing),
        Mode::Native,
    );
    until("paired", Duration::from_secs(5), || {
        host_page::road() == Some("Native")
    })
    .await;
    let result = download(&pc);
    host_page::hide();
    host.shutdown().await;
    result
}
