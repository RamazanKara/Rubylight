//! Timing report v1 on the paired control connection, with post-stop
//! transfers using the native bulk budget when connected.
use super::super::{Feature, HostCapabilities};
use super::*;
use rubylight_native_api::timing_report::{
    Action, CHUNK_BYTES, FETCH_BYTES, Request as Call, Status, TRANSFER,
};

pub enum TimingReply {
    State(Status),
    Bytes(Vec<u8>),
}

impl<P> crate::http::Client<P> {
    /// Explicit advertisement from a receiver that can participate. An older
    /// host just returns its usual feature set.
    pub fn timing_capabilities(&self) -> Result<NativeCapabilities, Error> {
        self.native(
            "capabilities?timing_v1=1",
            None,
            MAX_JSON_BYTES,
            READ_TIMEOUT,
        )
    }

    /// Run on a cancellable worker. Retry a busy or interrupted transfer from
    /// Status.next (or the next download offset), never restart the report.
    pub fn timing_report(
        &self,
        caps: &HostCapabilities,
        call: &Call,
    ) -> Result<TimingReply, Error> {
        if !caps.has(Feature::TimingReport) {
            return Err(Error::NotFound(String::new()));
        }
        let data = serde_json::to_vec(call).map_err(|e| Error::Malformed(e.to_string()))?;
        if data.len() > CHUNK_BYTES {
            return Err(Error::Io(std::io::ErrorKind::InvalidInput.into()));
        }
        if !matches!(call.action, Action::Append(_) | Action::Fetch { .. }) {
            return self
                .native("stream/timing", Some(&data), 32768, ACTION_READ_TIMEOUT)
                .map(TimingReply::State);
        }
        let path = TRANSFER.trim_start_matches('/');
        let target = self.url_target(path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(ACTION_READ_TIMEOUT),
            },
            body_limit: 32768,
        };
        let body = Some(Body::json(&data));
        let send = || {
            self.bulk_buffered(&request, "POST", &[], body, &self.cancel)
                .unwrap_or_else(|| {
                    transport::send_request("POST", &request, &self.cancel, &[], body)
                })
        };
        let mut response = send()?;
        for ticks in [5, 10, 20] {
            if response.status != 503 {
                break;
            }
            for _ in 0..ticks {
                if self.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            response = send()?;
        }
        if matches!(call.action, Action::Fetch { .. }) && response.status == 200 {
            if response.body.is_empty() || response.body.len() > FETCH_BYTES {
                return Err(Error::Io(std::io::ErrorKind::InvalidData.into()));
            }
            return Ok(TimingReply::Bytes(response.body));
        }
        decode(response, path).map(TimingReply::State)
    }
}
