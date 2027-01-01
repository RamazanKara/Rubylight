//! `POST /usb/attach`: the USB devices of a client that is about to launch, so they are there when
//! the game starts (`docs/native-api.md`, "USB forwarding"). It carries the control stream's own
//! messages and answers, and the checks are the ones made there.
use super::{Failure, Reply, caller, guest, json, read_body};
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_stream::{state::Shared, tls::Connection, usb_forward::Rules};
use rubylight_native_api::{
    error::ErrorCode,
    usb::{UsbAttach, UsbAttachAnswer, valid_start},
};
use rubylight_protocol::usb::UsbMessage;
use std::time::{Duration, Instant};

pub(super) async fn attach(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    let asked = parse(&read_body(request).await?)?;
    let host = h.clone();
    // The driver and the lock screen are asked, which may block.
    let answer = tokio::task::spawn_blocking(move || {
        let guest = guest(&host, &client);
        // Its launch may join another player's game: that player is asked first. Once the stream
        // runs, the host knows whether this one is a guest.
        let attaches = matches!(asked.message, Some((_, UsbMessage::AttachRequest { .. })));
        if attaches && !guest && host.device_guests.requires_guest_gate(&host, &client) {
            return Err(Failure::new(
                ErrorCode::HostInUse,
                "Another device plays on this PC. USB devices come once your stream runs.",
            ));
        }
        let permitted = !guest && client.allows_usb();
        let message = asked
            .message
            .map(|(version, message)| (version, Rules::now(&host, permitted), message));
        Ok(host
            .usb
            .ahead(&client, &asked.start, message, Instant::now()))
    })
    .await
    .map_err(|error| Failure::internal("bring a USB device", error))??;
    if h.usb.needs_sweeper() {
        tokio::spawn(async move {
            while h.usb.sweep_ahead(Instant::now()) {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    let messages = answer.iter().filter_map(UsbMessage::encode).collect();
    Ok(json(StatusCode::OK, &UsbAttachAnswer { messages }))
}

struct Asked {
    start: String,
    message: Option<(u8, UsbMessage)>,
}

fn parse(body: &[u8]) -> Result<Asked, Failure> {
    let refused = |why: &str| Failure::new(ErrorCode::InvalidRequest, why);
    let UsbAttach { start, message } = serde_json::from_slice(body)
        .map_err(|_| refused("Send the start and a USB message as JSON."))?;
    if !valid_start(&start) {
        return Err(refused("The start is 1 to 32 letters or digits."));
    }
    let message = match message {
        Some(bytes) => Some((
            UsbMessage::version(&bytes),
            UsbMessage::decode(&bytes).ok_or_else(|| refused("That is no USB message."))?,
        )),
        None => None,
    };
    Ok(Asked { start, message })
}
