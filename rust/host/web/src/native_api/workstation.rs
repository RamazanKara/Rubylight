//! Paired Work routes. The runtime re-resolves the exact grant and member
//! before executing. A catalog, game grant or second screen is insufficient.
use super::{Failure, Reply, caller, json, read_body_limit, require};
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_session::{
    native::VIEW,
    state::Client,
    workstation::native::{self, CallerGrant, Facts},
};
use butterpollo_stream::{
    state::Shared,
    tls::Connection,
    workstation::{
        runtime::{Request as Operation, access_path},
        services,
    },
};
use rubylight_native_api::{error::ErrorCode, workstation as wire};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const _: () = assert!(super::MAX_BODY == wire::MAX_REQUEST_BYTES);

pub(super) fn offered(h: &Shared, c: &Connection) -> bool {
    if !there(h) || c.second_screen {
        return false;
    }
    let Ok(client) = caller(h, c) else {
        return false;
    };
    let Ok(paired) = h.paired.read() else {
        return false;
    };
    h.work_access
        .viewer_evidence(&paired.clients, &client, access_path(c.peer))
        .is_some()
}

/// Work can be reached, or only the Windows password at the PC is missing. A device sees Work
/// then too, and its start is answered with that.
fn there(h: &Shared) -> bool {
    h.work_runtime.get().is_some() || services::needs_password(h)
}

/// What a device hears while Work waits for the password: nothing runs, and a start needs
/// somebody at the PC.
fn before_the_password(
    h: &Shared,
    c: &Connection,
    client: &Client,
    r: &Operation,
) -> Result<serde_json::Value, ErrorCode> {
    if !services::needs_password(h) {
        return Err(ErrorCode::PermissionRequired);
    }
    let path = access_path(c.peer);
    let paired = h.paired.read().map_err(|_| ErrorCode::Internal)?;
    let grant = match h
        .work_access
        .control_evidence(&paired.clients, client, path)
    {
        Some(access) => CallerGrant::control(&access),
        None => h
            .work_access
            .viewer_evidence(&paired.clients, client, path)
            .map(|access| CallerGrant::viewer(&access))
            .ok_or(ErrorCode::PermissionRequired)?,
    };
    drop(paired);
    let answer = match r {
        Operation::Status => serde_json::to_value(native::status(&grant, &Facts::absent(), &[])),
        Operation::Session(wire::SessionRequest {
            request_id,
            action: wire::SessionAction::Start {},
            ..
        }) if grant.can_control() => {
            let message = services::password_at_the_pc(h);
            serde_json::to_value(wire::SessionReply::Refused {
                request_id: *request_id,
                reason: wire::RefusalReason::RevisionConflict,
                message: message.into(),
                code: rubylight_native_api::workstation_refusals::code_for(message).map(Into::into),
            })
        }
        _ => return Err(ErrorCode::NoSession),
    };
    answer.map_err(|_| ErrorCode::Internal)
}

fn failure(code: ErrorCode) -> Failure {
    let message = match code {
        ErrorCode::PermissionRequired => "An active Work grant is required.",
        ErrorCode::NotSessionOwner => "This device’s connection to Work has expired.",
        ErrorCode::RevisionConflict => {
            "Work changed on the PC, so check its status before continuing."
        }
        ErrorCode::NoSession => "Work isn’t running on this PC.",
        ErrorCode::InvalidRequest | ErrorCode::InvalidValue => "This Work request is invalid.",
        ErrorCode::SessionBusy => "Another Work request is in progress.",
        ErrorCode::TemporarilyUnavailable => "This Work action is unavailable.",
        _ => "Control of Work is unavailable.",
    };
    Failure::new(code, message)
}

/// The host's own words for a refused request, where it has some.
fn explained(code: ErrorCode, why: Option<&'static str>) -> Failure {
    match why {
        Some(why) => Failure::new(code, why),
        None => failure(code),
    }
}

async fn gate(h: &Shared, c: &Connection) -> Result<(), Failure> {
    let client = caller(h, c)?;
    require(&client, VIEW, "View streams")?;
    if c.second_screen || !there(h) {
        return Err(failure(ErrorCode::PermissionRequired));
    }
    let (h, c) = (h.clone(), c.clone());
    if !tokio::task::spawn_blocking(move || offered(&h, &c))
        .await
        .unwrap_or(false)
    {
        return Err(failure(ErrorCode::PermissionRequired));
    }
    Ok(())
}

struct Cancellation(Arc<AtomicBool>);
impl Drop for Cancellation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release)
    }
}
async fn dispatch(h: Shared, c: Connection, r: Operation) -> Reply {
    if let Operation::Displays(wire::DisplaysRequest {
        operation: wire::DisplaysOperation::Apply { displays, .. },
        ..
    }) = &r
        && displays.len() > 1
    {
        return Err(Failure::new(ErrorCode::InvalidValue, "This Windows child session supports one display. Select one display to apply resolution, scale and orientation.").into());
    }
    let launched = match &r {
        Operation::Apps(wire::AppsRequest {
            operation: wire::AppsOperation::Launch { app_id },
            ..
        }) => Some(*app_id),
        _ => None,
    };
    let cancel = Cancellation(Arc::default());
    let flag = cancel.0.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<_, Failure> {
        // Recheck live pairing and View permission right before executing.
        let client = caller(&h, &c)?;
        require(&client, VIEW, "View streams")?;
        if c.second_screen {
            return Err(failure(ErrorCode::PermissionRequired));
        }
        let Some(runtime) = h.work_runtime.get() else {
            return before_the_password(&h, &c, &client, &r).map_err(failure);
        };
        runtime
            .request(&h, &client, access_path(c.peer), r, &flag)
            .map_err(|code| {
                // Only for the device that may start programs: any other is refused before.
                let why = launched
                    .filter(|_| code == ErrorCode::TemporarilyUnavailable)
                    .and_then(|app_id| runtime.why_not_started(app_id));
                explained(code, why)
            })
    })
    .await
    .map_err(|_| failure(ErrorCode::Internal))??;
    Ok(json(StatusCode::OK, &result))
}
pub(super) async fn status(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    gate(&h, &c).await?;
    dispatch(h, c, Operation::Status).await
}
macro_rules! route {
    ($name:ident,$op:ident) => {
        pub(super) async fn $name(
            State(h): State<Shared>,
            Extension(c): Extension<Connection>,
            request: Request,
        ) -> Reply {
            gate(&h, &c).await?;
            let bytes = read_body_limit(request, wire::MAX_REQUEST_BYTES).await?;
            let op = Operation::$op(
                serde_json::from_slice(&bytes).map_err(|_| failure(ErrorCode::InvalidRequest))?,
            );
            dispatch(h, c, op).await
        }
    };
}
route!(session, Session);
route!(viewers, Viewers);
route!(displays, Displays);
route!(apps, Apps);
route!(manage, Manage);
route!(browser, Browser);
route!(files, Files);

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_stream::state::test_support::Fixture;

    #[test]
    fn a_refused_launch_says_why_and_keeps_its_code() {
        let code = ErrorCode::TemporarilyUnavailable;
        let why = "This app was updated on the PC.";
        let told = explained(code, Some(why));
        assert_eq!((told.code, told.message.as_str()), (code, why));
        assert_eq!(explained(code, None).message, failure(code).message);
    }

    /// After a restart of a PC with Credential Guard nothing runs until somebody has typed the
    /// password. A device still sees Work, and its start says where.
    #[tokio::test]
    async fn a_device_sees_work_and_hears_that_the_password_is_missing() {
        use butterpollo_session::workstation::access::{Grant, Update};
        let f = Fixture::new();
        f.client(VIEW);
        let h = &f.host;
        let give = |grant| {
            let paired = h.paired.read().unwrap();
            let seen = h.work_access.snapshot(&paired.clients).unwrap();
            let update = Update::Grant {
                expected_revision: seen.revision,
                id: seen.devices[0].id.clone(),
                grant,
            };
            h.work_access.update(&paired.clients, update).unwrap();
        };
        let asked = |request: Operation| async {
            let reply = dispatch(h.clone(), f.connection(true), request).await;
            let body = reply.map_err(|refused| refused.0.code)?.into_body();
            let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            Ok(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap())
        };
        let start = || {
            Operation::Session(wire::SessionRequest {
                attachment: String::new(),
                generation: 0,
                request_id: 7,
                expected_generation: 0,
                expected_revision: 0,
                action: wire::SessionAction::Start {},
            })
        };
        give(Grant {
            control: true,
            ..Grant::view_only()
        });
        assert!(!offered(h, &f.connection(true)));
        assert_eq!(asked(start()).await, Err(ErrorCode::PermissionRequired));

        services::pretend_password(h, true);
        assert!(offered(h, &f.connection(true)));
        let status = asked(Operation::Status).await.unwrap();
        assert_eq!(
            (&status["phase"], &status["ready"]),
            (&"ended".into(), &false.into())
        );
        let said = asked(start()).await.unwrap();
        assert_eq!(said["result"], "refused");
        assert_eq!(said["request_id"], 7);
        assert_eq!(said["code"], "password_needed");

        // Who may only watch can't start Work, with the password or without.
        give(Grant::view_only());
        assert!(asked(Operation::Status).await.is_ok());
        assert_eq!(asked(start()).await, Err(ErrorCode::NoSession));
        give(Grant::default());
        assert!(!offered(h, &f.connection(true)));
        assert_eq!(
            asked(Operation::Status).await,
            Err(ErrorCode::PermissionRequired)
        );
    }
}
