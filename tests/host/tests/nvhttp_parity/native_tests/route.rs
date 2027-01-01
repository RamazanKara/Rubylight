//! The Hub's routes as the native protocol carries them (`rubylight_protocol::native::route`): a
//! request and its answer go through the JSON of that method and back, and the PC's router is the
//! one that answers over HTTPS. Each answer is the one HTTPS has, and no header of it is missing.
use super::hub::{add_device, png_bytes, send_target, send_with_headers};
use super::*;
use rubylight_protocol::native::route::{
    HEADERS, Headers, REQUEST_HEADERS, RouteAnswer, RouteRequest,
};

/// `send_with_headers` with nothing on the way but what the method carries.
async fn by_route(
    s: &Setup,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Reply {
    let of = |name: &str| {
        let value = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        value.map(|(_, value)| (*value).to_owned())
    };
    let sent = RouteRequest {
        verb: method.to_owned(),
        target: format!("{PREFIX}{path}"),
        kind: of("Content-Type"),
        bytes: body.len() as u64,
        headers: named(&REQUEST_HEADERS, of),
    };
    let sent = RouteRequest::decode(sent.encode().unwrap().as_bytes()).unwrap();
    let kind = sent.kind.iter().map(|kind| ("content-type", &**kind));
    let others = sent.headers.iter().map(|(name, value)| (*name, &**value));
    let headers: Vec<(&str, &str)> = kind.chain(others).collect();
    assert_eq!(sent.bytes, body.len() as u64);
    let reply = send_target(
        &s.f,
        &s.connection,
        &sent.verb,
        &sent.target,
        &headers,
        body,
    )
    .await;

    let of = |name: &str| {
        let value = reply.headers.get(name);
        value.map(|value| value.to_str().unwrap().to_owned())
    };
    let answer = RouteAnswer {
        kind: of("content-type"),
        bytes: reply.body.len() as u64,
        headers: named(&HEADERS, of),
    };
    let answer = RouteAnswer::decode(answer.encode().unwrap().as_bytes()).unwrap();
    assert_eq!(answer.bytes, reply.body.len() as u64);
    let kind = answer.kind.map(|kind| ("content-type", kind));
    let headers = kind.into_iter().chain(answer.headers);
    let headers = headers.map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()));
    Reply {
        headers: headers.collect(),
        ..reply
    }
}

fn named(known: &[&'static str], of: impl Fn(&str) -> Option<String>) -> Headers {
    let known = known.iter();
    known.filter_map(|name| Some((*name, of(name)?))).collect()
}

/// A Hub with one cover and one profile, `couch` at revision 2, and the cover's path.
async fn hub() -> (Setup, String) {
    let s = Setup::new();
    let cover = s.host().directory.join("custom-cover.png");
    std::fs::write(&cover, png_bytes(600, 900)).unwrap();
    let app = {
        let mut apps = s.host().apps.write().unwrap();
        let path = Value::String(cover.to_string_lossy().into_owned());
        apps[0].extra.insert("image-path".into(), path);
        apps[0].id()
    };
    for revision in ["\"0\"", "\"1\""] {
        let headers = [("Content-Type", "application/json"), ("If-Match", revision)];
        let path = "/hub/profiles/couch";
        let reply = send_with_headers(&s.f, &s.connection, "PUT", path, &headers, profile()).await;
        assert!(reply.status.is_success(), "{}", reply.text());
    }
    (s, format!("/hub/covers/{app}"))
}

fn profile() -> Vec<u8> {
    serde_json::to_vec(&json!({ "scope": "device", "name": "Couch" })).unwrap()
}

#[tokio::test]
async fn the_hub_answers_a_route_as_it_does_https() {
    let json = ("Content-Type", "application/json");
    for (method, path, headers, status) in [
        (
            "PUT",
            "/hub/profiles/new",
            vec![json, ("If-Match", "\"0\"")],
            201,
        ),
        (
            "PUT",
            "/hub/profiles/couch",
            vec![json, ("If-Match", "\"2\"")],
            200,
        ),
        (
            "PUT",
            "/hub/profiles/couch",
            vec![json, ("If-Match", "\"1\"")],
            409,
        ),
        ("PUT", "/hub/profiles/couch", vec![json], 400),
        (
            "DELETE",
            "/hub/profiles/couch",
            vec![("If-Match", "\"1\"")],
            409,
        ),
        (
            "DELETE",
            "/hub/profiles/couch",
            vec![("If-Match", "\"2\"")],
            200,
        ),
        ("DELETE", "/hub/profiles/couch", vec![], 400),
        ("GET", "/hub/covers/", vec![], 200),
        ("GET", "/hub/snapshot", vec![], 200),
        ("GET", "/hub/snapshot?all_devices=1", vec![], 403),
        ("GET", "/hub/nothing", vec![], 404),
    ] {
        let body = if method == "PUT" {
            profile()
        } else {
            Vec::new()
        };
        let (s, cover) = hub().await;
        let path = if path == "/hub/covers/" { &cover } else { path };
        let https =
            send_with_headers(&s.f, &s.connection, method, path, &headers, body.clone()).await;
        // What may have changed the PC needs another one.
        let s = if method == "GET" { s } else { hub().await.0 };
        let route = by_route(&s, method, path, &headers, body).await;
        same(
            &https,
            &route,
            status,
            &format!("{method} {path} {headers:?}"),
        );
    }
}

#[tokio::test]
async fn what_hasnt_changed_isnt_sent_again_over_a_route() {
    let (s, cover) = hub().await;
    for path in [&*cover, "/hub/snapshot", "/library"] {
        let first = by_route(&s, "GET", path, &[], Vec::new()).await;
        assert_eq!(first.status, StatusCode::OK);
        assert!(!first.body.is_empty());
        let tag = first.headers[header::ETAG].to_str().unwrap();
        let known = [("If-None-Match", tag)];
        let https = send_with_headers(&s.f, &s.connection, "GET", path, &known, Vec::new()).await;
        let route = by_route(&s, "GET", path, &known, Vec::new()).await;
        assert!(route.body.is_empty());
        same(&https, &route, 304, path);
    }
}

#[tokio::test]
async fn a_route_has_the_rights_of_the_device_that_asks() {
    let (mut s, _) = hub().await;
    s.connection = add_device(&s.f, "another", ALL, false);
    let headers = [("If-Match", "\"2\"")];
    by_route(&s, "DELETE", "/hub/profiles/couch", &headers, Vec::new())
        .await
        .assert_error(403, "host_control_required");
}

/// Status, body and every header.
fn same(https: &Reply, route: &Reply, status: u16, what: &str) {
    assert_eq!(https.status, status, "{what}: {}", https.text());
    assert_eq!(route.status, status, "{what}: {}", route.text());
    assert_eq!(body(https), body(route), "{what}");
    let named = |reply: &Reply| {
        let headers = reply.headers.iter();
        let mut headers: Vec<(String, String)> = headers
            // The number of bytes is in the JSON.
            .filter(|(name, _)| **name != header::CONTENT_LENGTH)
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_owned()))
            .collect();
        headers.sort();
        headers
    };
    assert_eq!(named(https), named(route), "{what}");
}

/// The body without the times and the PC's own id, which differ on two of them.
fn body(reply: &Reply) -> Result<Value, &[u8]> {
    let Ok(mut body) = serde_json::from_slice::<Value>(&reply.body) else {
        return Err(&reply.body);
    };
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.retain(|name, _| !name.ends_with("_unix_ms") && name != "host_unique_id");
                fields.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut body);
    Ok(body)
}
