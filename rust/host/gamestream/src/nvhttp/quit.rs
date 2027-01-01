//! `/cancel` and `/cancel-game`: what came of a quit ([`butterpollo_stream::quit`]), in Moonlight's XML.

use super::*;
pub(super) use butterpollo_stream::quit::cancel_snapshot;
use butterpollo_stream::quit::{QuitOutcome, quit_named, quit_running};
use std::sync::atomic::Ordering;

/// A distinct route keeps an older host from ignoring the target and
/// interpreting a stale request as an unconditional Moonlight cancel.
pub(super) async fn cancel_game(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    let Some(target) = args
        .get("target")
        .and_then(|value| rubylight_native_api::session::GameTarget::parse(value))
    else {
        return xml(400, &[], Some("A game to quit is required.".into()));
    };
    blocking(move || {
        let client = match authenticated(&h, &connection, butterpollo_session::state::LAUNCH_APPS) {
            Ok(client) => client,
            Err(e) => return xml(401, &[], Some(e.to_string())),
        };
        cancel_target(&h, &client, &target)
    })
    .await
}

pub(super) fn cancel_target(
    h: &Shared,
    client: &Client,
    target: &rubylight_native_api::session::GameTarget,
) -> Response {
    answer(quit_named(h, &client.uuid, target), Some(target))
}

/// `named` is the game a `/cancel-game` asked for.
fn answer(
    outcome: QuitOutcome,
    named: Option<&rubylight_native_api::session::GameTarget>,
) -> Response {
    let refused = |code, why: &str| xml(code, &[("cancel", "0".into())], Some(why.into()));
    match outcome {
        QuitOutcome::Done => {
            let mut fields = vec![("cancel", "1".into())];
            fields.extend(named.map(|target| ("GameQuitTarget", target.to_string())));
            xml(200, &fields, None)
        }
        QuitOutcome::Refused => refused(403, QUIT_REFUSED),
        QuitOutcome::Changed => refused(409, "The running game changed."),
        QuitOutcome::Busy => refused(503, "The PC is busy. Try again."),
    }
}

pub(super) async fn cancel(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    // Stopping waits for the app to exit and runs its undo commands.
    // A worker can sit in the queue longer than the launch it was meant to
    // cancel. Bind the request before either the wait or authentication.
    let epoch = h.launch_epoch.load(Ordering::Acquire);
    let returns = h.quick_suspend.returns();
    if let Some(ticket) = butterpollo_stream::quit::start_at_receipt(&h, &connection) {
        return blocking(move || {
            // Access may have changed while the request was queued.
            let client = match authenticated(&h, &connection, 1 << 26) {
                Ok(client) => client,
                Err(e) => return xml(401, &[], Some(e.to_string())),
            };
            answer(
                butterpollo_stream::quit::cancel_start(&h, &client.uuid, ticket),
                None,
            )
        })
        .await;
    }
    let target = cancel_snapshot(&h, epoch, returns).await;
    blocking(move || cancel_app(h, connection, target)).await
}
pub(super) fn cancel_app(
    h: Shared,
    connection: Connection,
    target: Option<QuitTarget>,
) -> Response {
    let client = match authenticated(&h, &connection, 1 << 26) {
        Ok(client) => client,
        Err(e) => return xml(401, &[], Some(e.to_string())),
    };
    answer(quit_running(&h, &client.uuid, target), None)
}

#[cfg(test)]
mod switch_tests;
