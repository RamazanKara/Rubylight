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
use tokio::{task::JoinSet, time::timeout};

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
    Child(Option<Arc<media::Link>>),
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
        ensure!(
            parent.key == key
                && parent.connection.close_reason().is_none()
                && parent.connection.remote_address() == device.connection.remote_address()
                && parent
                    .child
                    .as_ref()
                    .is_none_or(|child| child.close_reason().is_some())
        );
        let link = match &parent.media {
            Some(m) => Some(m.upgrade().filter(|l| l.live()).context("media closed")?),
            None => None,
        };
        parent.child = Some(device.connection.clone());
        Ok(Binding::Child(link))
    }
}

pub(super) async fn serve(
    device: &Device,
    mut urgent: Stream,
    link: Option<Arc<media::Link>>,
) -> Result<()> {
    let mut device = device.clone();
    device.link = link;
    let key = device_key(&device)?;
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
                    let Some(_slot)=slot else {file.reset(close::LIMIT);return};
                    let result=transfer(caller,&mut file).await;
                    if let Err(code)=result {file.reset(code);}
                });
            }
        }
    }
}

async fn transfer(mut caller: Device, file: &mut File) -> Result<(), u32> {
    let request = timeout(STALL, file.request())
        .await
        .map_err(|_| close::TIME)?
        .map_err(|_| close::FORMAT)?;
    caller.peer.second_screen = butterpollo_stream::paired_https::second_screen_query(
        request.target.split_once('?').map(|(_, q)| q),
    );
    let before = file_grant(&caller).map_err(|_| close::REVOKED)?;
    let end = butterpollo_stream::tls::ConnectionEnd::default();
    let cancelled = file.cancelled();
    let delivered = file.delivery();
    let result = tokio::select! {
        biased;
        _=cancelled=>Err(close::CANCELLED),
        _=caller.connection.closed()=>Err(close::CANCELLED),
        _=caller.grant_changed(before, file_grant)=>Err(close::REVOKED),
        result=async {
            body::dispatch(&caller,file,request,end.clone()).await?;
            if file_grant(&caller).ok()!=Some(before) {return Err(close::REVOKED);}
            file.finish().map_err(|_|close::CANCELLED)?;
            timeout(STALL,delivered).await.map_err(|_|close::TIME)?
                .then_some(()).ok_or(close::CANCELLED)
        }=>result,
    };
    end.finish(result.is_ok());
    result
}
