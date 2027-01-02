//! One connection, one type per stream. The record encoders live in the wire crate.
use crate::wire::{
    ALPN, record,
    route::{MAX_BYTES, RouteAnswer, RouteRequest},
    stream::{self, AnswerHead, RequestHead, close, method},
};
use quinn::{RecvStream, SendStream};
use rustls::pki_types::CertificateDer;
use std::{io, net::SocketAddr, time::Duration};
use tokio::time::timeout;

const READ: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Connection(pub(crate) quinn::Connection);

// Keep the peer's close/reset code available through io::Error::get_ref().
fn read_error(e: quinn::ReadExactError) -> io::Error {
    match e {
        quinn::ReadExactError::FinishedEarly(_) => io::ErrorKind::UnexpectedEof.into(),
        quinn::ReadExactError::ReadError(e) => e.into(),
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn limit() -> io::Error {
    io::ErrorKind::FileTooLarge.into()
}

impl Connection {
    /// Call only after the handshake has completed. Never accept early data.
    pub fn new(inner: quinn::Connection) -> io::Result<Self> {
        let data = inner
            .handshake_data()
            .and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok());
        if data.and_then(|d| d.protocol).as_deref() != Some(ALPN) {
            return Err(invalid());
        }
        let connection = Self(inner);
        connection.peer_certificate()?;
        Ok(connection)
    }

    pub fn peer_certificate(&self) -> io::Result<CertificateDer<'static>> {
        self.0
            .peer_identity()
            .and_then(|p| p.downcast::<Vec<CertificateDer<'static>>>().ok())
            .and_then(|c| c.into_iter().next())
            .ok_or_else(invalid)
    }
    /// Both sides call this after admission with Handshake::exporter_context.
    pub fn export_media(&self, context: &[u8], out: &mut [u8; 32]) -> io::Result<()> {
        self.0
            .export_keying_material(out, rubylight_wire::native_media::EXPORTER_LABEL, context)
            .map_err(|_| invalid())
    }

    /// A snapshot of the installed controller, including any shared window.
    pub fn congestion_state(&self) -> Box<dyn quinn::congestion::Controller> {
        self.0.congestion_state()
    }

    pub fn rtt(&self) -> Duration {
        self.0.rtt()
    }

    /// Count of peer-issued `NEW_CONNECTION_ID` frames received so far.
    pub fn new_connection_ids(&self) -> u64 {
        self.0.stats().frame_rx.new_connection_id
    }

    pub fn remote_address(&self) -> SocketAddr {
        self.0.remote_address()
    }
    pub fn close(&self, code: u32) {
        self.0.close(code.into(), b"");
    }
    /// A failed stream may leave the connection available for OPERATION.
    pub fn close_reason(&self) -> Option<quinn::ConnectionError> {
        self.0.close_reason()
    }
    pub async fn closed(&self) -> quinn::ConnectionError {
        self.0.closed().await
    }
    pub fn paired(&self) {
        self.0.set_receive_window((4u32 << 20).into());
        self.0.set_max_concurrent_bi_streams(16u32.into());
    }

    pub async fn open(&self, kind: u16) -> io::Result<Stream> {
        let (send, recv) = self.0.open_bi().await?;
        let mut s = Stream::new(send, recv, kind)?;
        s.send.write_all(&stream::head(kind)).await?;
        Ok(s)
    }

    /// Cancel safe up to accepting a stream. A slow or unknown head resets only that stream.
    pub async fn accept(&self) -> io::Result<Stream> {
        self.incoming().await?.await
    }

    /// Take a stream without waiting on its first bytes. The returned future can run
    /// independently of later streams, including when a peer stalls the head.
    pub async fn incoming(
        &self,
    ) -> io::Result<impl Future<Output = io::Result<Stream>> + Send + use<>> {
        let (mut send, mut recv) = self.0.accept_bi().await?;
        Ok(async move {
            let mut head = [0; stream::HEAD_BYTES];
            let kind = match timeout(READ, recv.read_exact(&mut head)).await {
                Err(_) => Err(close::TIME),
                Ok(Err(_)) => Err(close::FORMAT),
                Ok(Ok(())) => stream::open(head),
            };
            match kind {
                Ok(kind) => Stream::new(send, recv, kind),
                Err(code) => {
                    let _ = send.reset(code.into());
                    let _ = recv.stop(code.into());
                    Err(invalid())
                }
            }
        })
    }

    /// The caller sets the overall timeout (approval can take five minutes). max_body is
    /// the receiving route's limit, checked before reading any reply body.
    pub async fn request(&self, request: &Request, max_body: usize) -> io::Result<Answer> {
        let mut s = self.open(stream::REQUEST).await?;
        let head = RequestHead {
            method: request.method,
            operation: request.operation,
            flags: 0,
            json: request.json.len().try_into().map_err(|_| limit())?,
        };
        if head.json > stream::json_limit(head.method) {
            return Err(limit());
        }
        if request.length(MAX_BYTES as usize)? != request.body.len() {
            return Err(invalid());
        }
        s.write_message(&head.encode(), &request.json, &request.body)
            .await?;
        let mut bytes = [0; stream::ANSWER_HEAD_BYTES];
        s.read(&mut bytes).await?;
        let head = AnswerHead::decode(&bytes, request.method)
            .filter(|h| h.flags == 0)
            .ok_or_else(invalid)?;
        let json = s.bytes(head.json as usize).await?;
        let len = answer_length(request.method, head.status, &json, max_body)?;
        let body = s.body(len).await?;
        Ok(Answer {
            status: head.status,
            json,
            body,
        })
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: u16,
    pub operation: u64,
    pub json: Vec<u8>,
    pub body: Vec<u8>,
}

impl Request {
    fn length(&self, max_body: usize) -> io::Result<usize> {
        if self.method != method::ROUTE {
            return Ok(0);
        }
        let route = RouteRequest::decode(&self.json).map_err(|_| invalid())?;
        checked_length(route.bytes, max_body)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub json: Vec<u8>,
    pub body: Vec<u8>,
}

fn checked_length(n: u64, max_body: usize) -> io::Result<usize> {
    if n > MAX_BYTES || n > max_body as u64 {
        return Err(limit());
    }
    Ok(n as usize)
}

fn answer_length(method: u16, status: u16, json: &[u8], max_body: usize) -> io::Result<usize> {
    if method != method::ROUTE
        && !(matches!(method, method::OPERATION | method::FETCH) && status == 200)
    {
        return Ok(0);
    }
    checked_length(
        RouteAnswer::decode(json).ok_or_else(invalid)?.bytes,
        max_body,
    )
}

#[derive(Debug)]
pub struct Stream {
    pub(crate) send: SendStream,
    pub(crate) recv: RecvStream,
    kind: u16,
    first_read: bool,
    first_write: bool,
}

impl Stream {
    fn new(send: SendStream, recv: RecvStream, kind: u16) -> io::Result<Self> {
        // Quinn sends the largest priority first.
        let priority = match kind {
            stream::URGENT | stream::TEXT => 4,
            stream::STATE => 3,
            stream::REQUEST => 2,
            stream::USB => 1,
            stream::FILE => 0,
            _ => return Err(invalid()),
        };
        send.set_priority(priority).map_err(io::Error::other)?;
        Ok(Self {
            send,
            recv,
            kind,
            first_read: true,
            first_write: true,
        })
    }

    pub fn kind(&self) -> u16 {
        self.kind
    }
    pub fn reset(&mut self, code: u32) {
        let _ = self.send.reset(code.into());
        let _ = self.recv.stop(code.into());
    }

    pub(crate) async fn read(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.recv.read_exact(buf).await.map_err(read_error)
    }
    pub(crate) async fn bytes(&mut self, n: usize) -> io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        self.fill(&mut buf, n).await?;
        Ok(buf)
    }

    async fn fill(&mut self, buf: &mut Vec<u8>, n: usize) -> io::Result<()> {
        buf.clear();
        while buf.len() < n {
            let chunk = self
                .recv
                .read_chunk(n - buf.len(), true)
                .await?
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            buf.extend_from_slice(&chunk.bytes);
        }
        Ok(())
    }

    async fn body(&mut self, n: usize) -> io::Result<Vec<u8>> {
        // Grow with received bytes, not a length claimed by a peer.
        let bytes = self.recv.read_to_end(n).await.map_err(|e| match e {
            quinn::ReadToEndError::Read(e) => io::Error::from(e),
            quinn::ReadToEndError::TooLong => limit(),
        })?;
        if bytes.len() != n {
            return Err(invalid());
        }
        Ok(bytes)
    }

    fn record_limit(&self, first: bool) -> io::Result<usize> {
        Ok(match self.kind {
            stream::URGENT if first => record::MAX_HELLO,
            stream::URGENT => record::MAX_URGENT,
            stream::TEXT => record::MAX_TEXT,
            stream::STATE => record::MAX_STATE,
            stream::USB => record::MAX_USB,
            _ => return Err(invalid()),
        })
    }

    /// A complete encoded wire record, including its head.
    pub async fn write_record(&mut self, bytes: &[u8]) -> io::Result<()> {
        let max = self.record_limit(self.first_write)?;
        let parsed = if self.kind == stream::USB {
            record::next_usb(bytes)
        } else {
            record::next(bytes, max)
        };
        if parsed
            .map_err(|_| limit())?
            .is_none_or(|(_, n)| n != bytes.len())
        {
            return Err(invalid());
        }
        self.send.write_all(bytes).await?;
        self.first_write = false;
        Ok(())
    }

    /// Borrows the caller's reusable buffer. Decoding the type belongs to its stream handler.
    pub async fn read_record<'a>(
        &mut self,
        buf: &'a mut Vec<u8>,
    ) -> io::Result<record::Record<'a>> {
        let max = self.record_limit(self.first_read)?;
        let mut head = [0; 6];
        let usb = self.kind == stream::USB;
        // An idle channel can be perfectly healthy. Bound the whole record
        // once the first byte has arrived, including a partial header.
        self.read(&mut head[..1]).await?;
        timeout(READ, async {
            self.read(&mut head[1..if usb { 6 } else { 4 }]).await?;
            let n = u32::from_le_bytes([head[2], head[3], head[4], head[5]]) as usize;
            if n > max {
                self.reset(close::LIMIT);
                return Err(limit());
            }
            self.fill(buf, n).await
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
        self.first_read = false;
        Ok(record::Record {
            kind: u16::from_le_bytes([head[0], head[1]]),
            body: buf,
        })
    }

    /// After both hellos, read and write independently. A pending read
    /// may have consumed part of a head and must survive an outgoing event.
    pub fn split_urgent(self) -> io::Result<(UrgentReader, UrgentWriter)> {
        if self.kind != stream::URGENT || self.first_read || self.first_write {
            return Err(invalid());
        }
        Ok((UrgentReader(self.recv), UrgentWriter(self.send)))
    }

    /// Decide whether to admit the method and how many raw bytes this route may take
    /// before the body is read. The deadline covers the entire request, including FIN.
    pub async fn read_request(
        &mut self,
        admit: impl FnOnce(u16, &[u8]) -> Result<usize, u32>,
    ) -> io::Result<Request> {
        self.read_request_if(|_| true, admit).await
    }

    /// Check the method before accepting even the first JSON byte.
    pub async fn read_request_if(
        &mut self,
        allowed: impl FnOnce(u16) -> bool,
        admit: impl FnOnce(u16, &[u8]) -> Result<usize, u32>,
    ) -> io::Result<Request> {
        if self.kind != stream::REQUEST {
            return Err(invalid());
        }
        let result = timeout(READ, async {
            let mut raw = [0; stream::REQUEST_HEAD_BYTES];
            self.read(&mut raw).await?;
            let head = RequestHead::decode(&raw).ok_or_else(limit)?;
            if head.flags != 0 {
                return Err(invalid());
            }
            if !allowed(head.method) {
                self.reset(close::NOT_ALLOWED);
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let json = self.bytes(head.json as usize).await?;
            let max = admit(head.method, &json).map_err(|code| {
                self.reset(code);
                io::Error::from(io::ErrorKind::PermissionDenied)
            })?;
            let mut request = Request {
                method: head.method,
                operation: head.operation,
                json,
                body: vec![],
            };
            request.body = self.body(request.length(max)?).await?;
            Ok(request)
        })
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        if let Err(e) = &result {
            match e.kind() {
                io::ErrorKind::PermissionDenied => {}
                io::ErrorKind::TimedOut => self.reset(close::TIME),
                io::ErrorKind::FileTooLarge => self.reset(close::LIMIT),
                _ => self.reset(close::FORMAT),
            }
        }
        result
    }

    async fn write_message(&mut self, head: &[u8], json: &[u8], body: &[u8]) -> io::Result<()> {
        self.send.write_all(head).await?;
        self.send.write_all(json).await?;
        self.send.write_all(body).await?;
        self.send.finish().map_err(io::Error::other)
    }

    /// Completes only on explicit peer cancellation, never on loss of the connection.
    pub fn cancelled(&self) -> impl Future<Output = ()> + Send + use<> {
        let stopped = self.send.stopped();
        async move {
            if !matches!(stopped.await, Ok(Some(_))) {
                std::future::pending::<()>().await
            }
        }
    }

    /// Completes after FIN and acknowledgement of every response byte, or a peer reset.
    /// Keep a handle before calling answer for operations that wait for delivery.
    pub fn delivery(&self) -> impl Future<Output = bool> + Send + use<> {
        let stopped = self.send.stopped();
        async move { matches!(stopped.await, Ok(None)) }
    }

    pub async fn answer(mut self, method: u16, answer: &Answer) -> io::Result<()> {
        self.send_answer(method, answer).await
    }

    /// Retain the stream for a reset if permission changes before the peer acknowledges FIN.
    pub async fn send_answer(&mut self, method: u16, answer: &Answer) -> io::Result<()> {
        if self.kind != stream::REQUEST || !(100..=599).contains(&answer.status) {
            return Err(invalid());
        }
        if answer.json.len() > stream::json_limit(method) as usize {
            return Err(limit());
        }
        if answer_length(method, answer.status, &answer.json, MAX_BYTES as usize)?
            != answer.body.len()
        {
            return Err(invalid());
        }
        let head = AnswerHead {
            status: answer.status,
            flags: 0,
            json: answer.json.len() as u32,
        };
        self.write_message(&head.encode(), &answer.json, &answer.body)
            .await
    }
}

#[derive(Debug)]
pub struct UrgentReader(RecvStream);
#[derive(Debug)]
pub struct UrgentWriter(SendStream);

impl UrgentReader {
    pub async fn read_record<'a>(
        &mut self,
        buf: &'a mut Vec<u8>,
    ) -> io::Result<record::Record<'a>> {
        let mut head = [0; 4];
        self.0
            .read_exact(&mut head[..1])
            .await
            .map_err(read_error)?;
        timeout(READ, async {
            self.0
                .read_exact(&mut head[1..])
                .await
                .map_err(read_error)?;
            let n = usize::from(u16::from_le_bytes([head[2], head[3]]));
            if n > record::MAX_URGENT {
                let _ = self.0.stop(close::LIMIT.into());
                return Err(limit());
            }
            buf.resize(n, 0);
            self.0.read_exact(buf).await.map_err(read_error)
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
        Ok(record::Record {
            kind: u16::from_le_bytes([head[0], head[1]]),
            body: buf,
        })
    }
}

impl UrgentWriter {
    pub async fn write_record(&mut self, bytes: &[u8]) -> io::Result<()> {
        if record::next(bytes, record::MAX_URGENT)
            .map_err(|_| limit())?
            .is_none_or(|(_, n)| n != bytes.len())
        {
            return Err(invalid());
        }
        self.0.write_all(bytes).await.map_err(Into::into)
    }

    /// Close the outgoing urgent stream cleanly and wait for the peer to
    /// acknowledge its final bytes before tearing down the connection.
    pub async fn finish(&mut self) -> io::Result<()> {
        self.0.finish().map_err(io::Error::other)?;
        let _ = self.0.stopped().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{connect, pair};

    #[tokio::test]
    async fn malformed_and_oversized_requests_reset_only_their_stream() {
        let (server, client) = pair(false);
        let (host, device) = connect(&server, &client).await;
        let (mut send, _recv) = device.0.open_bi().await.unwrap();
        send.write_all(&stream::head(u16::MAX)).await.unwrap();
        assert!(host.accept().await.is_err());
        assert_eq!(
            send.stopped().await.unwrap(),
            Some(close::UNKNOWN_STREAM.into())
        );
        for (size, extra) in [(stream::MAX_JSON + 1, false), (0, true)] {
            let mut s = device.open(stream::REQUEST).await.unwrap();
            let head = RequestHead {
                method: method::IDENTIFY,
                json: size,
                ..Default::default()
            };
            s.send.write_all(&head.encode()).await.unwrap();
            if extra {
                s.send.write_all(&[1]).await.unwrap();
            }
            s.send.finish().unwrap();
            let mut t = host.accept().await.unwrap();
            assert!(t.read_request(|_, _| Ok(0)).await.is_err());
        }
        let mut s = device.open(stream::URGENT).await.unwrap();
        s.send.write_all(&[1, 0, 255, 255]).await.unwrap();
        let mut t = host.accept().await.unwrap();
        let mut buf = vec![];
        assert!(t.read_record(&mut buf).await.is_err());
        assert_eq!(buf.capacity(), 0);
    }

    #[tokio::test]
    async fn native_input_partial_record_has_a_deadline() {
        let (server, client) = pair(false);
        let (host, device) = connect(&server, &client).await;
        let mut s = device.open(stream::TEXT).await.unwrap();
        s.send.write_all(&[1]).await.unwrap();
        let mut t = host.accept().await.unwrap();
        tokio::time::pause();
        let mut buf = vec![];
        let (result, ()) = tokio::join!(
            t.read_record(&mut buf),
            tokio::time::advance(READ + Duration::from_secs(1))
        );
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::TimedOut);
        assert!(buf.is_empty());
    }
    #[tokio::test]
    async fn slow_request_cannot_extend_the_read_deadline() {
        let (server, client) = pair(false);
        let (host, device) = connect(&server, &client).await;
        let _s = device.open(stream::REQUEST).await.unwrap();
        let mut t = host.accept().await.unwrap();
        tokio::time::pause();
        let (result, ()) = tokio::join!(
            t.read_request(|_, _| Ok(0)),
            tokio::time::advance(READ + Duration::from_secs(1))
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn denied_methods_do_not_wait_for_json_and_records_grow_only_as_received() {
        let (server, client) = pair(false);
        let (host, peer) = connect(&server, &client).await;
        let mut call = peer.open(stream::REQUEST).await.unwrap();
        let head = RequestHead {
            method: method::ROUTE,
            flags: 0,
            operation: 0,
            json: stream::json_limit(method::ROUTE),
        };
        call.send.write_all(&head.encode()).await.unwrap();
        let mut incoming = host.accept().await.unwrap();
        let err = timeout(
            Duration::from_secs(1),
            incoming.read_request_if(|_| false, |_, _| unreachable!()),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(peer.close_reason().is_none());
        let mut record = peer.open(stream::STATE).await.unwrap();
        let mut head = [0; 4];
        head[2..].copy_from_slice(&(record::MAX_STATE as u16).to_le_bytes());
        record.send.write_all(&head).await.unwrap();
        record.send.finish().unwrap();
        let mut incoming = host.accept().await.unwrap();
        let mut data = vec![];
        assert!(incoming.read_record(&mut data).await.is_err());
        assert_eq!(data.capacity(), 0);
    }
}
