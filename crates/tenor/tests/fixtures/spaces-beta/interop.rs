use std::process::{Command, Stdio};

use super::{Fixture, MEMBER, WORLD, json_body, space};
use atproto_identity::key::to_public;
use axum::body::to_bytes;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_rules::Did;
use motet_tenor::keys::Purpose;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn sdk<T: DeserializeOwned>(step: &str, input: &Value) -> T {
    let mut child = Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/spaces-beta"))
        .args(["client.mjs", step])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the Spaces beta fixture with Node.js 22+ after installing the fixture dependencies");
    serde_json::to_writer(child.stdin.take().expect("SDK stdin is piped"), input)
        .expect("send in-memory fixture data to the SDK driver");
    let result = child.wait_with_output().expect("wait for the SDK driver");
    assert!(
        result.status.success(),
        "Spaces beta SDK step {step}: {}",
        String::from_utf8(result.stderr).expect("SDK diagnostics are UTF-8")
    );
    serde_json::from_slice(&result.stdout).expect("SDK driver returns JSON")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoRequest {
    headers: Vec<(String, String)>,
    key_share: String,
    shared_secret: String,
}

/// The released JavaScript SDK can delegate, use a tenor-issued credential, and
/// authenticate the complete private archive. Matching mistakes in both Rust
/// peers would otherwise hide incompatible signature or STAR encodings.
#[tokio::test]
async fn released_sdk_reads_private_archive() {
    let f = Fixture::new().await;
    let space = space();
    let uri = space.to_string();
    let delegation: String = sdk(
        "delegate",
        &json!({
            "member": MEMBER,
            "memberKey": URL_SAFE_NO_PAD.encode(f.member.bytes()),
            "authority": WORLD,
            "space": uri,
        }),
    );
    let mint = f.mint_token(&delegation, &space).await;
    let status = mint.status();
    let mint = json_body(mint).await;
    assert_eq!(status, StatusCode::OK, "tenor rejected SDK delegation: {mint}");
    let credential = mint["credential"].as_str().expect("tenor issued a credential");
    let kem = f
        .handle
        .reader()
        .key(&Did::new(WORLD), Purpose::Kem)
        .await
        .unwrap()
        .unwrap();
    let request: RepoRequest = sdk(
        "request",
        &json!({
            "credential": credential,
            "space": uri,
            "authority": WORLD,
            "holderKey": URL_SAFE_NO_PAD.encode(f.holder.bytes()),
            "signingKey": to_public(&f.world).unwrap().to_string(),
            "kemKey": to_public(&kem).unwrap().to_string(),
        }),
    );
    let headers: HeaderMap = request
        .headers
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            )
        })
        .collect();
    let response = f
        .get(
            "com.atproto.space.getRepo",
            &[("space", &uri), ("repo", WORLD)],
            headers,
        )
        .await;
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await.unwrap();
    assert_eq!(parts.status, StatusCode::OK, "tenor rejected SDK request: {bytes:?}");
    let headers: Vec<_> = parts
        .headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.to_str().unwrap()))
        .collect();
    let records: Vec<String> = sdk(
        "verify",
        &json!({
            "headers": headers,
            "archive": URL_SAFE_NO_PAD.encode(bytes),
            "space": uri,
            "repo": WORLD,
            "keyShare": request.key_share,
            "sharedSecret": request.shared_secret,
        }),
    );
    assert_eq!(
        records,
        ["group.opensocial.access/self", "group.opensocial.profile/self"]
    );
}
