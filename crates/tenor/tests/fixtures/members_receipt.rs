use atproto_identity::plc::PlcState;
use motet_lexicons::at_motet_pilot_tenor_getmembersworldcreationreceipt::{GetMembersWorldCreationReceiptOutput, NSID};
use sha2::{Digest as _, Sha256};

use super::*;

fn attempt(f: &Fixture, reserved: &ReserveWorldOutput) -> (Did, Operation, Value) {
    let operation = Fixture::signed(reserved, &f.rotation);
    let did = atproto_identity::plc::Did::from_genesis(&operation)
        .expect("signed genesis DID")
        .to_string();
    let bytes = atproto_dasl::to_vec(&operation).expect("canonical signed genesis");
    let fingerprint = URL_SAFE_NO_PAD.encode(Sha256::digest(&bytes));
    let input = json!({"reservation": reserved.reservation, "did": did, "signedFingerprint": fingerprint});
    (Did::new(did), operation, input)
}

async fn receipt(f: &Fixture, path: &str, body: Value, token: Option<&str>) -> (StatusCode, Value) {
    let mut request = Request::post(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = f
        .router()
        .oneshot(
            request
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("receipt response");
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .expect("receipt has privacy header"),
        "private, no-store"
    );
    response_json(response).await
}

async fn durable_entries(f: &Fixture) -> Vec<(Bytes, Bytes)> {
    f.shard
        .reader()
        .scan(b"", None, usize::MAX)
        .await
        .expect("durable state")
}

/// Receipt reads follow the committed local state, not the PLC response, and do not spend a token or advance an intent.
#[tokio::test]
async fn receipt_tracks_only_the_durable_signed_attempt() {
    let mut f = Fixture::with_members_world_writes(true).await;
    let (reserved, _) = reserve(&f, reservation(&f, "receipt-op", "receipt.motet.test", false)).await;
    let (did, operation, input) = attempt(&f, &reserved);
    let finish = json!({"reservation": reserved.reservation, "signedOperation": operation});
    let path = format!("/xrpc/{NSID}");
    let token = f.token_with_jti(OWNER, f.hosting.service_did(), NSID, None);
    assert_eq!(
        receipt(&f, &path, input.clone(), Some(&token)).await.0,
        StatusCode::NOT_FOUND
    );
    f.plc.script(Fault::refuse(503, "Unavailable"));
    assert_eq!(
        account_call(&f, FINISH, finish.clone()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let mut shard = f.reopened_shard().await;
    // Establish the checkpoint before measuring state across the read requests.
    shard.checkpoint().await.expect("checkpoint the signed intent");
    f.shard = running(shard);
    // The PLC operation may have landed, but the tenor has not reconciled it.
    let mut directory_state = PlcState::new();
    operation.apply_to(&mut directory_state);
    let plc_document = serde_json::to_value(directory_state.to_document(did.as_str())).expect("PLC document");
    f.plc.set_document(did.as_str(), plc_document);
    let before = durable_entries(&f).await;
    let log = motet_log::Log::new(Arc::clone(&f.store), "identity");
    let next = log.writer().await.expect("read durable log head").next();
    let event = f
        .shard
        .reader()
        .get(keys::EVENT_SEQ)
        .await
        .expect("read durable firehose position");
    for _ in 0..2 {
        assert_eq!(
            receipt(&f, &path, input.clone(), Some(&token)).await,
            (StatusCode::OK, json!({"status":"submitted"}))
        );
    }
    assert!(
        durable_entries(&f).await == before,
        "receipt reads must not write new shard state"
    );
    assert!(
        log.read_from(next).await.expect("read log suffix").is_empty(),
        "receipt reads must not append durable log entries"
    );
    assert_eq!(
        f.shard
            .reader()
            .get(keys::EVENT_SEQ)
            .await
            .expect("read firehose position again"),
        event,
        "receipt reads must not emit firehose events"
    );
    assert!(
        world::get(f.shard.reader(), &did)
            .await
            .expect("no reconcile")
            .is_none()
    );
    assert_eq!(f.plc.submission_count(), 1);

    assert_eq!(account_call(&f, FINISH, finish).await.0, StatusCode::OK);
    assert_eq!(f.plc.submission_count(), 1, "finish reconciled existing PLC operation");
    f.reopen().await;
    check_completed_receipt(&f, &did, input, &token).await;
}

async fn check_completed_receipt(f: &Fixture, did: &Did, input: Value, token: &str) {
    let path = format!("/xrpc/{NSID}");
    let (status, found) = receipt(f, &path, input.clone(), Some(token)).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let output: GetMembersWorldCreationReceiptOutput =
        serde_json::from_value(found.clone()).expect("generated receipt contract");
    assert_eq!(output.did.as_deref(), Some(did.as_str()));
    assert_eq!(
        found,
        json!({"status":"created", "did":did, "handle":"receipt.motet.test", "sceneRead":"membersOnly"})
    );

    // Model later hosting and owner changes without altering the birth receipt.
    let mut current = world::get(f.shard.reader(), did)
        .await
        .expect("identity lookup")
        .expect("World");
    current.handle = "new-handle.motet.test".into();
    current.owner = Did::new(OTHER);
    current.document.also_known_as.clear();
    current.document.service.clear();
    write(
        f,
        keys::world_info(did),
        serde_json::to_vec(&current).expect("updated identity"),
    )
    .await;
    assert_eq!(
        receipt(f, &path, input.clone(), Some(token)).await,
        (StatusCode::OK, found)
    );

    f.shard
        .submit(Entry::Write(Write {
            mutations: vec![Mutation {
                key: keys::world_info(did).into(),
                value: None,
            }],
            events: Vec::new(),
        }))
        .await
        .expect("writer response")
        .expect("seed a missing World behind a committed receipt");
    let (status, response) = receipt(f, &path, input, Some(token)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!response.to_string().contains(did.as_str()));
    assert_eq!(f.plc.submission_count(), 1);
}

/// The exact owner, original host, method, and full signed fingerprint are required; receipt misses do not enumerate drafts.
#[tokio::test]
async fn receipt_masks_nonmatching_drafts_and_checks_current_token_scope() {
    let f = Fixture::with_members_world_writes(true).await;
    let (reserved, _) = reserve(&f, reservation(&f, "match-op", "match.motet.test", false)).await;
    let (did, operation, exact) = attempt(&f, &reserved);
    assert_eq!(
        account_call(
            &f,
            FINISH,
            json!({"reservation":reserved.reservation,"signedOperation":operation})
        )
        .await
        .0,
        StatusCode::OK
    );
    let public = f.reserve("receipt-legacy.motet.test", false).await;
    let (_, public_op, public_input) = attempt(&f, &public);
    assert_eq!(f.create(&public, &public_op).await.0, StatusCode::OK);
    let path = format!("/xrpc/{NSID}");
    let token = f.token(OWNER, f.hosting.service_did(), NSID);
    let missing = receipt(&f, &path, json!({}), Some(&token)).await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    let other = f.token(OTHER, f.hosting.service_did(), NSID);
    assert_eq!(receipt(&f, &path, exact.clone(), Some(&other)).await, missing);
    assert_eq!(receipt(&f, &path, public_input, Some(&token)).await, missing);
    let digest = exact
        .get("signedFingerprint")
        .and_then(Value::as_str)
        .expect("signed fingerprint");
    for (field, value) in [
        ("reservation", json!("X".repeat(43))),
        ("did", json!("did:web:tenant.example")),
        ("did", json!("did:plc:ewvi7nxzyoun6zhxrhs64oiz")),
        ("signedFingerprint", json!(URL_SAFE_NO_PAD.encode([7; 32]))),
        ("signedFingerprint", json!(format!("{digest}="))),
    ] {
        let mut changed = exact.clone();
        changed
            .as_object_mut()
            .expect("request object")
            .insert(field.into(), value);
        assert_eq!(
            receipt(&f, &path, changed, Some(&token)).await,
            missing,
            "mismatch of {field}"
        );
    }
    let wrong_method = f.token(OWNER, f.hosting.service_did(), FINISH);
    let wrong_audience = f.token(OWNER, did.as_str(), NSID);
    let encoded = format!("/xrpc/{}", NSID.replacen('.', "%2E", 1));
    for rejected in [None, Some(wrong_method.as_str()), Some(wrong_audience.as_str())] {
        assert_eq!(
            receipt(&f, &encoded, exact.clone(), rejected).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    // Advance the persisted token clock so a JWT valid at ingress has expired on the writer.
    let then = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs() + 120;
    write(
        &f,
        keys::SERVICE_TOKEN_CLOCK.to_vec(),
        Bytes::copy_from_slice(&then.to_be_bytes()),
    )
    .await;
    assert_eq!(
        receipt(&f, &path, exact, Some(&token)).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(f.plc.submission_count(), 2);
}

/// Production's default router has no receipt capability, even for an authenticated owner.
#[tokio::test]
async fn receipt_requires_operator_opt_in() {
    let f = Fixture::new().await;
    let path = format!("/xrpc/{NSID}");
    let token = f.token(OWNER, f.hosting.service_did(), NSID);
    assert_eq!(
        receipt(&f, &path, json!({}), Some(&token)).await.0,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(f.plc.submission_count(), 0);
}
