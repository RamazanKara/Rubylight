//! Windows Firewall, for Home's "Allow Rubylight": `POST /api/firewall/allow` turns off the rules
//! that shut this host out, names them and puts setup's back, only when somebody asks.
//! Console-only: API tokens cannot reach it.

use super::error;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use butterpollo_stream::{host_warnings, state::Shared};
use serde_json::json;

fn running_ports(h: &Shared) -> anyhow::Result<(u16, bool)> {
    let ports = h.started_config.ports()?;
    Ok((ports.http, h.native_play_port() == Some(ports.https)))
}

pub(super) async fn allow(h: &Shared) -> Response {
    let h = h.clone();
    match tokio::task::spawn_blocking(move || {
        let (base, native) = running_ports(&h)?;
        host_warnings::allow_through_firewall(&h.directory, &h.warnings, base, native)
    })
    .await
    {
        Ok(Ok(turned_off)) => {
            Json(json!({"status": true, "turned_off": turned_off})).into_response()
        }
        Ok(Err(reason)) => error(StatusCode::CONFLICT, &format!("{reason:#}")),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_play_firewall_keeps_started_ports_until_restart() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        f.host.record_native_play_bind(47984);
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("port".into(), "48989".into());
        assert_eq!(f.host.config_snapshot().ports().unwrap().http, 48989);
        assert_eq!(super::running_ports(&f.host).unwrap(), (47989, true));
    }

    #[test]
    fn api_tokens_cannot_change_the_firewall() {
        assert!(
            !super::super::token_catalog()
                .iter()
                .any(|scope| scope.path.contains("firewall"))
        );
    }
}
