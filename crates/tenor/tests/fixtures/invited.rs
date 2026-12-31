use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::Query;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};

use super::*;

const MEMBERSHIP: &str = "at.motet.pilot.play.membership";
const ABSENT: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const DIFFERENT: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
pub(super) const BUSY: &str = "did:plc:dddddddddddddddddddddddd";
const REDIRECT: &str = "did:plc:cccccccccccccccccccccccc";

pub(super) fn document(f: &Fixture, did: &str, endpoint: &str) {
    let key = to_public(&f.signing).expect("public service key").to_string();
    f.plc.set_document(
        did,
        json!({
            "id": did,
            "verificationMethod": [{"id":"#atproto", "controller":did, "type":"Multikey",
                "publicKeyMultibase": key.strip_prefix("did:key:").expect("multikey")}],
            "service": [{"id":"#atproto_pds", "type":"AtprotoPersonalDataServer", "serviceEndpoint":endpoint}]
        }),
    );
}

async fn account(
    Query(query): Query<HashMap<String, String>>,
    axum::extract::State(active): axum::extract::State<Arc<AtomicBool>>,
) -> Response {
    let Some(did) = query.get("did") else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match did.as_str() {
        BUSY => StatusCode::TOO_MANY_REQUESTS.into_response(),
        ABSENT => StatusCode::NOT_FOUND.into_response(),
        DIFFERENT => Json(json!({"did":OWNER, "active":true})).into_response(),
        REDIRECT => Redirect::temporary("/active").into_response(),
        _ => Json(json!({"did":did, "active":did == OWNER || active.load(Ordering::SeqCst)})).into_response(),
    }
}

pub(super) async fn invited(f: &mut Fixture) -> Arc<AtomicBool> {
    let active = Arc::new(AtomicBool::new(true));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind PDS");
    let endpoint = format!("http://{}", listener.local_addr().expect("PDS address"));
    let app = Router::new()
        .route("/xrpc/com.atproto.sync.getRepoStatus", get(account))
        .route("/active", get(|| async { Json(json!({"did":REDIRECT,"active":true})) }))
        .with_state(Arc::clone(&active));
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve PDS") });
    for did in [OWNER, STRANGER, ABSENT, DIFFERENT, REDIRECT, BUSY] {
        document(f, did, &endpoint);
    }
    f.invited = Some(endpoint.parse().expect("PDS origin"));
    active
}

/// Anyone can claim our PDS in their own DID. A direct, correctly signed
/// reservation must not allocate a handle unless the host confirms that DID.
#[tokio::test]
async fn invited_creation_checks_the_signing_document_and_the_pinned_host() {
    let mut f = Fixture::with_scene_policy(true).await;
    let active = invited(&mut f).await;
    let method = api::RESERVE_MEMBERS_WORLD.nsid;
    let key = to_public(&f.signing).expect("rotation key").to_string();
    let body = json!({"op":"reserve", "handle":"invited.motet.test", "rotationKey":key, "tenorRotationKey":false});
    let reserve = |did: &str| {
        let token = f.token(did, f.hosting.service_did(), method);
        let body = body.clone();
        let fixture = &f;
        async move { fixture.post_token(method, body, &token).await.0 }
    };
    for did in [ABSENT, DIFFERENT] {
        assert_eq!(reserve(did).await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(reserve(REDIRECT).await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reserve(BUSY).await, StatusCode::SERVICE_UNAVAILABLE);
    active.store(false, Ordering::SeqCst);
    assert_eq!(reserve(STRANGER).await, StatusCode::UNAUTHORIZED);
    document(&f, OWNER, "https://elsewhere.test");
    assert_eq!(reserve(OWNER).await, StatusCode::UNAUTHORIZED);
    active.store(true, Ordering::SeqCst);
    assert_eq!(reserve(STRANGER).await, StatusCode::OK);
}

async fn accept_request(f: &Fixture, body: Body) -> Response {
    let token = f.token(STRANGER, WORLD, MEMBERSHIP);
    let request = Request::post(format!("/xrpc/{MEMBERSHIP}"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body)
        .expect("membership request");
    f.router().oneshot(request).await.expect("router response")
}

/// A slow upload cannot spend the invitation on the strength of the account
/// check before the body. A later, valid request must still be able to join.
#[tokio::test]
async fn a_delayed_acceptance_requires_a_current_hosted_account() {
    let mut f = Fixture::with_scene_policy(true).await;
    let active = invited(&mut f).await;
    let offer = turns::succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let join = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    let payload = join.to_string();
    let inactive = Arc::clone(&active);
    let body = Body::from_stream(futures::stream::once(async move {
        tokio::task::yield_now().await;
        inactive.store(false, Ordering::SeqCst);
        Ok::<_, axum::Error>(payload)
    }));
    let result = accept_request(&f, body).await;
    assert_eq!(result.status(), StatusCode::UNAUTHORIZED);
    active.store(true, Ordering::SeqCst);
    let current = turns::succeed(&f, MEMBERSHIP, json!({"world":WORLD,"action":"status"}), OWNER).await;
    assert_eq!(current["invitations"], offer["invitations"]);
    assert_eq!(f.post(MEMBERSHIP, join, STRANGER).await.0, StatusCode::OK);
}

/// A service can report an account active after a move. Suppress the receipt,
/// not the commit, and let the player confirm it on their return.
#[tokio::test]
async fn a_move_during_acceptance_withholds_the_receipt_without_claiming_rejection() {
    let mut f = Fixture::with_scene_policy(true).await;
    let _active = invited(&mut f).await;
    let offer = turns::succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let join = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    let payload = join.to_string();
    let (send, dispatched) = tokio::sync::oneshot::channel();
    let body = Body::from_stream(futures::stream::once(async move {
        send.send(()).expect("waiting for dispatch");
        Ok::<_, axum::Error>(payload)
    }));
    // The complete body is ready on first poll. Drive the request to its
    // shard wait before moving the account, without racing a sleep.
    let mut request = std::pin::pin!(accept_request(&f, body));
    tokio::select! {
        biased;
        result = &mut request => panic!("request returned before dispatch: {}", result.status()),
        read = dispatched => read.expect("authenticated body read"),
    }
    document(&f, STRANGER, "https://elsewhere.test");
    let (status, failure) = response(request.await).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{failure}");
    assert!(!failure.to_string().contains(WORLD));
    let current = turns::succeed(&f, MEMBERSHIP, json!({"world":WORLD,"action":"status"}), OWNER).await;
    assert_eq!(current["invitations"], json!([]));
    document(&f, STRANGER, f.invited.as_ref().expect("hosted PDS").as_str());
    assert_eq!(f.post(MEMBERSHIP, join, STRANGER).await.0, StatusCode::OK);
}

/// An old World invitation cannot admit an account that has left the player
/// host. Refusals preserve the invitation and public Worlds remain federated.
#[tokio::test]
async fn invited_membership_rechecks_the_host_at_acceptance_and_private_writes() {
    let mut f = Fixture::with_scene_policy(true).await;
    let active = invited(&mut f).await;
    let invite = json!({"world":WORLD,"action":"invite","member":STRANGER,"op":"invite"});
    active.store(false, Ordering::SeqCst);
    assert_eq!(f.post(MEMBERSHIP, invite.clone(), OWNER).await.0, StatusCode::FORBIDDEN);
    active.store(true, Ordering::SeqCst);
    let (status, reply) = f.post(MEMBERSHIP, invite.clone(), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let join = json!({"world":WORLD,"action":"accept","revision":reply["invitations"][0]["revision"],"op":"accept"});
    active.store(false, Ordering::SeqCst);
    assert_eq!(
        f.post(MEMBERSHIP, join.clone(), STRANGER).await.0,
        StatusCode::UNAUTHORIZED
    );
    active.store(true, Ordering::SeqCst);
    assert_eq!(f.post(MEMBERSHIP, join, STRANGER).await.0, StatusCode::OK);
    document(&f, OWNER, "https://elsewhere.test");
    assert_eq!(
        f.post(OPEN_MEMBERS, private_input("blocked"), OWNER).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(f.post(ADMIT, json!({}), OWNER).await.0, StatusCode::UNAUTHORIZED);
    let mut public = Fixture::new().await;
    public.invited = f.invited;
    assert_eq!(public.post(MEMBERSHIP, invite, OWNER).await.0, StatusCode::OK);
}
