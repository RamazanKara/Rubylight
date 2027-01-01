//! What a client's device really is: its own descriptors, read over the tunnel before this PC's
//! USB/IP driver hears of it, and checked again in every answer the driver gets later. The
//! client's word for it (0x553A) and its import reply are not evidence.

use super::Requested;
use anyhow::{Context, Result, bail, ensure};
use rubylight_protocol::usb::network::{
    is_class as is_network_class, is_model as is_network_model,
};
use rubylight_protocol::usbip::{self as wire, Header};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const GET_DESCRIPTOR: u8 = 6;
/// Device to host, standard, device.
const STANDARD_IN: u8 = 0x80;
const DEVICE: u8 = 1;
const CONFIGURATION: u8 = 2;
const INTERFACE: u8 = 4;
const OTHER_SPEED: u8 = 7;
const ASSOCIATION: u8 = 11;
const OBJECT_STORE: u8 = 15;
const DEVICE_BYTES: usize = 18;
const CONFIGURATION_BYTES: usize = 9;
/// Linux's limit too; a device with more is not one we know how to judge.
const MAX_CONFIGURATIONS: u8 = 8;
/// The relay's own seqnums, out of the way of the driver's, which count up from 1.
const FIRST_SEQNUM: u32 = 0xffff_ff00;
/// The compatible IDs by which Windows loads a network driver whatever the interface says.
const NETWORK_IDS: [&[u8; 8]; 2] = [b"RNDIS\0\0\0", b"WINNCM\0\0"];

/// A client's network adapter, which this PC takes only with its owner's tick.
#[derive(Debug)]
pub(super) struct NetworkAdapter;
impl std::fmt::Display for NetworkAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the device is a network adapter, which this PC does not take")
    }
}
impl std::error::Error for NetworkAdapter {}

/// The classes a configuration's interfaces and associations name.
fn classes(configuration: &[u8]) -> impl Iterator<Item = (u8, (u8, u8, u8))> + '_ {
    let mut rest = configuration;
    std::iter::from_fn(move || {
        loop {
            let length = usize::from(*rest.first()?);
            if length < 2 || length > rest.len() {
                return None;
            }
            let (descriptor, tail) = rest.split_at(length);
            rest = tail;
            match (descriptor[1], descriptor) {
                (INTERFACE, [_, _, _, _, _, class, subclass, protocol, ..])
                | (ASSOCIATION, [_, _, _, _, class, subclass, protocol, ..]) => {
                    return Some((descriptor[1], (*class, *subclass, *protocol)));
                }
                _ => {}
            }
        }
    })
}

/// Checks what the device says about itself against what the client asked to attach.
#[derive(Clone, Copy, Debug)]
pub(super) struct Check {
    vid: u16,
    pid: u16,
    network_adapters: bool,
}
impl Check {
    pub(super) fn new(device: &Requested, network_adapters: bool) -> Self {
        Self {
            vid: device.vid,
            pid: device.pid,
            network_adapters,
        }
    }

    fn network(&self, found: bool) -> Result<bool> {
        if found && !self.network_adapters {
            return Err(NetworkAdapter.into());
        }
        Ok(found)
    }

    /// The device's `answer` to the control request `setup`, before anyone acts on it: whether it
    /// shows a network adapter, an error when that or the device itself is not what may be here.
    pub(super) fn answer(&self, setup: &[u8; 8], answer: &[u8]) -> Result<bool> {
        const VENDOR: u8 = 0x40;
        const KIND: u8 = 0x60;
        let descriptor =
            (setup[0] == STANDARD_IN && setup[1] == GET_DESCRIPTOR).then_some(setup[3]);
        match descriptor {
            Some(DEVICE) => {
                let mut found = false;
                if let [_, _, _, _, class, subclass, protocol, ..] = *answer {
                    found = is_network_class(class, subclass, protocol);
                }
                if let Some(&[a, b, c, d]) = answer.get(8..12).and_then(|m| m.first_chunk()) {
                    let (vid, pid) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
                    ensure!(
                        (vid, pid) == (self.vid, self.pid),
                        "the device says it is {vid:04x}:{pid:04x}, not {:04x}:{:04x}",
                        self.vid,
                        self.pid
                    );
                    found |= is_network_model(vid, pid);
                }
                self.network(found)
            }
            Some(CONFIGURATION | OTHER_SPEED) => self.network(
                classes(answer)
                    .any(|(_, (class, sub, protocol))| is_network_class(class, sub, protocol)),
            ),
            // Where Windows finds its compatible IDs.
            kind if kind == Some(OBJECT_STORE) || setup[0] & KIND == VENDOR => self.network(
                answer
                    .windows(8)
                    .any(|at| NETWORK_IDS.iter().any(|id| at == id.as_slice())),
            ),
            _ => Ok(false),
        }
    }
}

/// A device that may be attached.
#[derive(Debug)]
pub(super) struct Description {
    /// The client's `OP_REP_IMPORT`, for the driver's own import request.
    pub(super) import: Vec<u8>,
    /// bDeviceClass, or the first interface's class when that is 0.
    pub(super) class: u8,
    pub(super) is_network: bool,
}

/// Imports the device from the client and reads its device descriptor and every configuration.
pub(super) async fn read<T>(tunnel: &mut T, device: &Requested, check: Check) -> Result<Description>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let (import, described) = import(tunnel, device).await?;
    let mut control = Control {
        tunnel,
        devid: described.busnum << 16 | (described.devnum & 0xffff),
        seqnum: FIRST_SEQNUM,
        check,
        is_network: false,
    };
    let own = control
        .descriptor(DEVICE, 0, DEVICE_BYTES as u16)
        .await?
        .filter(|own| own.len() == DEVICE_BYTES)
        .context("the device did not describe itself")?;
    let (mut class, configurations) = (own[4], own[17]);
    ensure!(
        (1..=MAX_CONFIGURATIONS).contains(&configurations),
        "the device has {configurations} configurations"
    );
    for index in 0..configurations {
        let head = control
            .descriptor(CONFIGURATION, index, CONFIGURATION_BYTES as u16)
            .await?;
        let total = head
            .as_deref()
            .and_then(|head| Some(u16::from_le_bytes([*head.get(2)?, *head.get(3)?])));
        let Some(total) = total else {
            // Not read here, so not trusted either: the driver's own look is checked as well.
            ensure!(index > 0, "the device did not describe its interfaces");
            continue;
        };
        let all = control
            .descriptor(CONFIGURATION, index, total)
            .await?
            .unwrap_or_default();
        if class == 0 {
            class = classes(&all)
                .find(|(kind, _)| *kind == INTERFACE)
                .map_or(0, |(_, (class, ..))| class);
        }
    }
    Ok(Description {
        import,
        class,
        is_network: control.is_network,
    })
}

/// The client's import reply, which must be the device it asked to attach.
async fn import<T>(tunnel: &mut T, device: &Requested) -> Result<(Vec<u8>, wire::Device)>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let request = wire::import_request(&device.busid).context("the busid does not fit")?;
    tunnel.write_all(&request).await?;
    tunnel.flush().await?;
    let mut reply = vec![0; wire::OP_HEADER_BYTES + wire::DEVICE_BYTES];
    let (head, body) = reply.split_at_mut(wire::OP_HEADER_BYTES);
    tunnel
        .read_exact(head)
        .await
        .context("the client closed the tunnel")?;
    let header = wire::OpHeader::decode((&*head).try_into()?);
    ensure!(
        header.code == wire::OP_REP_IMPORT,
        "the client answered op {:#06x}",
        header.code
    );
    ensure!(header.status == 0, "the client refused the import");
    tunnel
        .read_exact(body)
        .await
        .context("the client closed the tunnel")?;
    let described = wire::Device::decode((&*body).try_into()?)
        .context("the client described the device badly")?;
    if described.busid != device.busid
        || described.vendor != device.vid
        || described.product != device.pid
    {
        bail!(
            "the client served {} {:04x}:{:04x}, not {} {:04x}:{:04x}",
            described.busid,
            described.vendor,
            described.product,
            device.busid,
            device.vid,
            device.pid
        );
    }
    Ok((reply, described))
}

/// The device's control endpoint, while nobody but the relay uses it.
struct Control<'a, T> {
    tunnel: &'a mut T,
    devid: u32,
    seqnum: u32,
    check: Check,
    is_network: bool,
}
impl<T: AsyncRead + AsyncWrite + Unpin> Control<'_, T> {
    /// One checked descriptor; none when the device refuses it.
    async fn descriptor(&mut self, kind: u8, index: u8, length: u16) -> Result<Option<Vec<u8>>> {
        let [low, high] = length.to_le_bytes();
        let setup = [STANDARD_IN, GET_DESCRIPTOR, index, kind, 0, 0, low, high];
        self.seqnum += 1;
        let submit = Header::Submit {
            base: wire::Base {
                seqnum: self.seqnum,
                devid: self.devid,
                direction: wire::DIR_IN,
                ep: 0,
            },
            flags: 0,
            length: length.into(),
            start_frame: 0,
            packets: wire::NOT_ISO,
            interval: 0,
            setup,
        };
        self.tunnel.write_all(&submit.encode()).await?;
        self.tunnel.flush().await?;
        let mut head = [0; wire::HEADER_BYTES];
        self.tunnel
            .read_exact(&mut head)
            .await
            .context("the client closed the tunnel")?;
        let Some(Header::RetSubmit {
            base,
            status,
            length: answered,
            packets,
            ..
        }) = Header::decode(&head)
        else {
            bail!("the client answered a descriptor request with something else");
        };
        ensure!(
            base.seqnum == self.seqnum,
            "the client answered seqnum {}, not {}",
            base.seqnum,
            self.seqnum
        );
        let payload = wire::reply_payload(
            wire::DIR_IN,
            length.into(),
            wire::NOT_ISO,
            answered,
            packets,
        )
        .context("the client's answer to a descriptor request does not fit it")?;
        let mut answer = vec![0; payload];
        self.tunnel
            .read_exact(&mut answer)
            .await
            .context("the client closed the tunnel")?;
        self.is_network |= self.check.answer(&setup, &answer)?;
        Ok((status == 0).then_some(answer))
    }
}

#[cfg(test)]
mod tests;
