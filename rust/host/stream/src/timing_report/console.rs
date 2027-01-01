//! Only the signed-in console can enumerate active streams and retained reports.
//! Never expose device names, certificates or clock origins to the page.
use super::*;
use serde_json::{Value, json};

pub fn list(h: &Shared) -> Vec<Value> {
    let reports = &h.timing_reports;
    let retained = reports
        .jobs
        .lock()
        .unwrap()
        .iter()
        .map(|j| (j.status.stream.clone(), j.status.attachment))
        .collect::<Vec<_>>();
    let streams = h
        .sessions
        .lock()
        .unwrap()
        .active
        .values()
        .cloned()
        .collect::<Vec<_>>();
    let mut keys = retained;
    for s in &streams {
        if eligible(h, s) && !keys.iter().any(|(key, _)| key == &s.launch.id) {
            keys.push((
                s.launch.id.clone(),
                s.timing_report.attachment.load(Acquire),
            ));
        }
    }
    keys.sort_unstable();
    keys.into_iter().filter_map(|(stream,attachment)| {
        let session = streams.iter().find(|s| s.launch.id == stream);
        let mode = session.map(|s| s.stream_mode());
        let available = session.is_some_and(|s| reports.waiting.lock().unwrap().contains(&s.launch.client.uuid));
        let Reply::State(s) = call(h,None,Request {version:MAJOR,stream,attachment,handle:0,action:Action::Status}).ok()? else {return None};
        Some(json!({
            "stream":s.stream,"attachment":attachment.to_string(),"handle":s.handle.to_string(),
            "width":mode.map(|m| m.width),"height":mode.map(|m| m.height),"rate":mode.map(|m|m.fps_millihz),
            "phase":s.phase,"available":available,"consent":s.consent,"host_only":s.host_only,
            "elapsed_ms":s.elapsed_ms,"remaining_ms":s.remaining_ms,"bytes":s.bytes,"partial":s.partial,
        }))
    }).collect()
}

pub fn download(h: &Shared, mut request: Request) -> Result<Vec<u8>, ErrorCode> {
    request.action = Action::Status;
    let Reply::State(s) = call(h, None, request.clone())? else {
        return Err(BAD);
    };
    if s.phase != Phase::Ready || request.handle != s.handle {
        return Err(BAD);
    }
    let mut zip = Vec::new();
    zip.try_reserve_exact(s.bytes as usize)
        .map_err(|_| ErrorCode::Internal)?;
    while zip.len() < s.bytes as usize {
        request.action = Action::Fetch {
            offset: zip.len() as u32,
        };
        let Reply::Bytes(chunk) = call(h, None, request.clone())? else {
            return Err(BAD);
        };
        zip.extend_from_slice(&chunk);
    }
    Ok(zip)
}
