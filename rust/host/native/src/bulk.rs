//! A second TLS connection can name exactly one live, proven parent on this
//! endpoint. Its only application streams are bounded, cancellable transfers.
mod body;
mod pace;

use crate::{
    Service,
    device::Device,
    media,
    operations::{device_key, file_grant},
};
use anyhow::{Context, Result, ensure};
use rubylight_native::{
    Connection, Stream,
    file::{File, IDLE, STALL},
    wire::{hello::BulkHello, stream::close},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::{sync::OwnedSemaphorePermit, task::JoinSet, time::timeout};

#[derive(Default)]
pub(super) struct Parents(Mutex<HashMap<[u8; 32], Parent>>);

struct Parent {
    connection: Connection,
    key: [u8; 32],
    media: Option<Weak<media::Link>>,
    child: Option<Connection>,
}

pub(super) enum Binding {
    Unpaired,
    Parent { _registration: Registration },
    Child(Option<Arc<media::Link>>, u32),
}

pub(super) struct Registration(Weak<Service>, [u8; 32]);

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(service) = self.0.upgrade() {
            let removed = service.parents.0.lock().unwrap().remove(&self.1);
            if let Some(child) = removed.and_then(|p| p.child) {
                child.close(close::DONE);
            }
        }
    }
}

impl Parents {
    pub fn register(&self, device: &Device, media: Option<&media::Guard>) -> Result<Binding> {
        let binding = device.connection.bulk_hello()?.first;
        let parent = Parent {
            connection: device.connection.clone(),
            key: device_key(device)?,
            media: media.map(|m| Arc::downgrade(&m.link)),
            child: None,
        };
        let mut table = self.0.lock().unwrap();
        ensure!(!table.contains_key(&binding));
        table.insert(binding, parent);
        Ok(Binding::Parent {
            _registration: Registration(Arc::downgrade(&device.service), binding),
        })
    }

    pub fn attach(&self, device: &Device, hello: BulkHello) -> Result<Binding> {
        let key = device_key(device)?;
        let mut table = self.0.lock().unwrap();
        let parent = table.get_mut(&hello.first).context("parent closed")?;
        // Resolve the Play link first so a Play bulk child is bound to the
        // proven media address rather than an unproven QUIC peer address.
        let link = match &parent.media {
            Some(m) => Some(m.upgrade().filter(|l| l.live()).context("media closed")?),
            None => None,
        };
        let expected = link.as_ref().map_or_else(
            || butterpollo_stream::network::udp_peer(parent.connection.remote_address()),
            |l| l.peer(),
        );
        let observed = butterpollo_stream::network::udp_peer(device.connection.remote_address());
        ensure!(
            parent.key == key
                && parent.connection.close_reason().is_none()
                && expected.ip().to_canonical() == observed.ip().to_canonical()
                && parent
                    .child
                    .as_ref()
                    .is_none_or(|child| child.close_reason().is_some())
        );
        parent.child = Some(device.connection.clone());
        Ok(Binding::Child(link, hello.receive_kib))
    }

    #[cfg(test)]
    pub(crate) fn close_children(&self) {
        for parent in self.0.lock().unwrap().values() {
            if let Some(child) = &parent.child {
                child.close(close::DONE);
            }
        }
    }
}

pub(super) async fn serve(device: &Device, mut urgent: Stream, receive_kib: u32) -> Result<()> {
    let key = device_key(device)?;
    let mut tasks = JoinSet::new();
    let mut buf = vec![];
    let control = urgent.read_record(&mut buf);
    tokio::pin!(control);
    loop {
        tokio::select! {
            _=&mut control=>return Ok(()),
            _=tokio::time::sleep(IDLE), if tasks.is_empty()=>return Ok(()),
            _=tasks.join_next(), if !tasks.is_empty()=>{},
            next=device.connection.incoming(), if tasks.len()<16 => {
                let next=next?;
                let caller=device.clone();
                let slot=device.service.limits.file(key);
                tasks.spawn(async move {
                    let Ok(stream)=next.await else {return};
                    let Ok(mut file)=File::new(stream) else {return};
                    let Some(slot)=slot else {file.reset(close::LIMIT);return};
                    let result=transfer(caller,&mut file,receive_kib,slot).await;
                    if let Err(code)=result {file.reset(code);}
                });
            }
        }
    }
}

async fn transfer(
    mut caller: Device,
    file: &mut File,
    receive_kib: u32,
    slot: OwnedSemaphorePermit,
) -> Result<(), u32> {
    let mut slot = Some(slot);
    let request = timeout(STALL, file.request())
        .await
        .map_err(|_| close::TIME)?
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                close::NOT_ALLOWED
            } else {
                close::FORMAT
            }
        })?;
    caller.peer.second_screen = butterpollo_stream::paired_https::second_screen_query(
        request.target.split_once('?').map(|(_, q)| q),
    );
    let before = file_grant(&caller).map_err(|_| caller.denial_code())?;
    let end = butterpollo_stream::tls::ConnectionEnd::default();
    let cancelled = file.cancelled();
    let delivered = file.delivery();
    let result = tokio::select! {
        biased;
        _=cancelled=>Err(close::CANCELLED),
        _=caller.connection.closed()=>Err(close::CANCELLED),
        _=caller.grant_changed(before, file_grant)=>Err(caller.denial_code()),
        result=async {
            body::dispatch(&caller,file,request,end.clone(),receive_kib).await?;
            if file_grant(&caller).ok()!=Some(before) {return Err(caller.denial_code());}
            // Release the per-device slot before sending FIN so a client that
            // immediately launches a queued transfer on FIN never races the
            // host's FIN-ACK wait (`delivered`) and hits close::LIMIT.
            drop(slot.take());
            file.finish().map_err(|_|close::CANCELLED)?;
            timeout(STALL,delivered).await.map_err(|_|close::TIME)?
                .then_some(()).ok_or(close::CANCELLED)
        }=>result,
    };
    end.finish(result.is_ok());
    result
}
