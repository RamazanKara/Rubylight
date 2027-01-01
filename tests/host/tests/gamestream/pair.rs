//! The legacy exchange through /pair, including both PIN verdicts and proof via TLS.
use super::*;
use crate::parity_tests::{device_request, one_time_pin};
use butterpollo_crypto::crypto;

fn start(id: &crypto::Identity) -> String {
    let args = device_request(id, "device", Some(("1234", "fixture")));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(args)
        .finish();
    format!("/pair?{query}")
}

async fn step(f: &Fixture, case: &str, param: &str, value: &[u8]) -> String {
    let path = format!("/pair?uniqueid=device&{param}={}", hex::encode(value));
    record(case, send(f, false, &path, None).await).await
}

#[tokio::test]
async fn gamestream_pairing() {
    for pin in ["4321", "1234"] {
        let f = host();
        let id = &f.host.identity;
        f.host.otp.lock().unwrap().typed = Some(one_time_pin("1234", "fixture", None));
        let body = record("pair/certificate", send(&f, false, &start(id), None).await).await;
        assert_eq!(
            field(&body, "plaincert"),
            hex::encode(id.certificate.as_bytes())
        );
        let aes = crypto::pin_key(&[0x12; 16], pin);
        let challenge = crypto::ecb(&aes, &[0x34; 16], true).unwrap();
        let reply = step(&f, "pair/challenge", "clientchallenge", &challenge).await;
        let encrypted = hex::decode(field(&reply, "challengeresponse")).unwrap();
        let response = crypto::ecb(&aes, &encrypted, false).unwrap();
        let secret = [0x56; 16];
        let proof = crypto::hash(&[&response[32..], &id.signature, &secret].concat());
        let reply = step(
            &f,
            "pair/response",
            "serverchallengeresp",
            &crypto::ecb(&aes, &proof, true).unwrap(),
        )
        .await;
        let signed = hex::decode(field(&reply, "pairingsecret")).unwrap();
        assert!(crypto::verify(&id.certificate, &signed[..16], &signed[16..]).unwrap());
        let ok = pin == "1234";
        step(
            &f,
            if ok {
                "pair/accepted"
            } else {
                "pair/wrong-pin"
            },
            "clientpairingsecret",
            &[&secret[..], &id.sign(&secret)].concat(),
        )
        .await;
        let challenge = "/pair?phrase=pairchallenge";
        get(
            &f,
            if ok { "pair/known" } else { "pair/unknown" },
            challenge,
        )
        .await;
        if ok {
            record(
                "pair/plain-challenge",
                send(&f, false, challenge, None).await,
            )
            .await;
            record("unpair/plain", send(&f, false, "/unpair", None).await).await;
            record("unpair/post", send(&f, true, "/unpair", Some(&[])).await).await;
            get(&f, "unpair/unknown", "/unpair").await;
            f.client(u32::MAX);
            get(&f, "unpair/get", "/unpair").await;
        }
    }
}

#[tokio::test]
async fn gamestream_pairing_refusals() {
    let f = host();
    let path = start(&f.host.identity);
    for (name, url) in [
        ("missing-id", "/pair"),
        ("invalid-id", "/pair?uniqueid=%3F"),
        ("unknown-phase", "/pair?uniqueid=device"),
        ("short", "/pair?uniqueid=device&clientchallenge=11"),
        (
            "no-session",
            "/pair?uniqueid=device&clientchallenge=00112233445566778899aabbccddeeff",
        ),
        ("expired", &path),
    ] {
        record(&format!("pair/{name}"), send(&f, false, url, None).await).await;
    }
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("enable_pairing".into(), "false".into());
    record("pair/off", send(&f, false, &path, None).await).await;
    let f = host();
    let other = crypto::Identity::from_pem(
        include_str!("../../../../rust/core/crypto/testdata/test-other.pem").into(),
        include_str!("../../../../rust/core/crypto/testdata/test-other.key").into(),
    )
    .unwrap();
    f.host.otp.lock().unwrap().typed = Some(one_time_pin("1234", "fixture", None));
    let first = send(&f, false, &start(&other), None).await;
    assert!(first.status().is_success());
    record("pair/busy", send(&f, false, &path, None).await).await;
}

#[tokio::test]
async fn gamestream_pake_routes() {
    use butterpollo_crypto::spake2::{ClientPairing, identity_fingerprint};
    use rubylight_protocol::session_cipher::{PAKE_FINISH_PATH, PAKE_START_PATH};
    use serde_json::{Value, json};

    let f = host();
    let post = |path, data: Value| {
        let request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(data.to_string()))
            .unwrap();
        router(f.gamestream.clone(), true)
            .layer(Extension(f.connection(true)))
            .oneshot(request)
    };
    let unknown = json!({"session_id":"missing","client_confirm_hex":hex::encode([0;32])});
    record(
        "pake/unknown",
        post(PAKE_FINISH_PATH, unknown).await.unwrap(),
    )
    .await;
    let bad = json!({"unique_id":"?","client_msg_hex":"00"});
    record("pake/invalid", post(PAKE_START_PATH, bad).await.unwrap()).await;
    f.host.otp.lock().unwrap().typed = Some(one_time_pin("1234", "fixture", None));
    let identity = &f.host.identity;
    let fp = identity_fingerprint(identity);
    let (client, msg) = ClientPairing::begin("1234", &fp, &fp).unwrap();
    let args = device_request(identity, "device", Some(("1234", "fixture")));
    let req = json!({"unique_id":"device","name":"Test","client_msg_hex":hex::encode(msg),
        "otp_auth":args["otpauth"], "salt_hex":args["salt"]});
    let raw = record("pake/start", post(PAKE_START_PATH, req).await.unwrap()).await;
    let reply: Value = serde_json::from_str(&raw).unwrap();
    let decode = |field: &str| hex::decode(reply[field].as_str().unwrap()).unwrap();
    let confirmation = client
        .finish(
            &decode("host_msg_hex"),
            &decode("host_confirm_hex").try_into().unwrap(),
        )
        .unwrap();
    let req =
        json!({"session_id":reply["session_id"],"client_confirm_hex":hex::encode(confirmation)});
    record(
        "pake/finish",
        post(PAKE_FINISH_PATH, req.clone()).await.unwrap(),
    )
    .await;
    record("pake/spent", post(PAKE_FINISH_PATH, req).await.unwrap()).await;
}
