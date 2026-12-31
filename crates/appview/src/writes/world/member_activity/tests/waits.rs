//! Change the World's decision only once PostgreSQL has actually blocked the request.

use std::time::Duration;

use atproto_identity::key::{KeyData, KeyType};
use atproto_identity::traits::IdentityResolver;
use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};
use axum::body::to_bytes;
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use chrono::Utc;
use motet_net::{Fetcher, Policy, identity::DidResolver};
use tokio::sync::watch;

use super::*;
use crate::auth::{Server, pds::Grant, scene_continuation::SceneUse};
use crate::writes::client::Client;

const APP: &str = "https://app.example.test";
const LABEL: &str = "Hidden table";

fn visible() -> Value {
    let mut entry = row(SCENE, FIRST);
    entry["label"] = json!(LABEL);
    entry["yourTurn"] = json!(true);
    entry["dueAt"] = json!("2027-01-03T18:45:00Z");
    page(json!([entry]))
}

fn token() -> impl axum::response::IntoResponse {
    let key = KeyData::new(KeyType::P256Private, vec![1; 32]);
    let now = u64::try_from(Utc::now().timestamp()).unwrap();
    let mut claims = Claims::new(JoseClaims {
        issuer: Some(ACTOR.into()),
        audience: Some(format!("{WORLD}#motet_tenor")),
        json_web_token_id: Some(uuid::Uuid::new_v4().to_string()),
        issued_at: Some(now),
        expiration: Some(now + 60),
        ..JoseClaims::default()
    });
    claims.private.insert("lxm".into(), tenor::NSID.into());
    let header = Header::try_from(key.clone()).unwrap();
    let signed = mint(&key, &header, &claims).unwrap();
    ([("dpop-nonce", "fixture")], Json(json!({"token":signed})))
}

async fn session_headers(auth: &Server, pds: &str, issuer: &str, scope: String) -> HeaderMap {
    let grant = Grant {
        did: ACTOR.into(),
        handle: "person.example.test".into(),
        pds: pds.into(),
        issuer: issuer.into(),
        token_endpoint: format!("{issuer}/token"),
        revocation_endpoint: None,
        access_token: "fixture".into(),
        refresh_token: "fixture".into(),
        expires_at: Utc::now().timestamp() + 600,
        scope,
        dpop_private_key: vec![1; 32],
    };
    let cookie = auth
        .members_world_seal()
        .create_session(&grant, Utc::now() + chrono::Duration::minutes(10))
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::ORIGIN, APP.parse().unwrap());
    headers.insert(
        header::COOKIE,
        format!("__Host-motet_session={cookie}").parse().unwrap(),
    );
    headers.insert("x-motet-account", ACTOR.parse().unwrap());
    headers
}

struct Fixture {
    state: Arc<State>,
    headers: HeaderMap,
    endpoint: String,
    reply: watch::Sender<(StatusCode, Value)>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Fixture {
    async fn new() -> Self {
        let pool = motet_testkit::services::database().await;
        crate::MIGRATOR.run(&pool).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let document = json!({"id":WORLD, "service":[{
            "id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":endpoint
        }]});
        let (reply, current) = watch::channel((StatusCode::OK, visible()));
        let world = move |Json(body): Json<Value>| {
            let (status, page) = current.borrow().clone();
            async move {
                assert_eq!(body, json!({"world":WORLD}));
                (status, Json(page))
            }
        };
        let host = axum::Router::new()
            .route(&format!("/{WORLD}"), get(move || async move { Json(document) }))
            .route("/xrpc/com.atproto.server.getServiceAuth", get(|| async { token() }))
            .route(&format!("/xrpc/{}", tenor::NSID), post(world));
        let task = tokio::spawn(async move { axum::serve(listener, host).await.unwrap() });
        let keys = tempfile::tempdir().unwrap();
        let signing = keys.path().join("signing");
        let session = keys.path().join("session");
        std::fs::write(&signing, [1; 32]).unwrap();
        std::fs::write(&session, [2; 32]).unwrap();
        let fetcher = Fetcher::new(Policy::default().allow_private()).unwrap();
        let resolver: Arc<dyn IdentityResolver> = Arc::new(DidResolver::new(fetcher.clone(), &endpoint));
        let client = Arc::new(
            Client::new(
                fetcher.clone(),
                Arc::clone(&resolver),
                &endpoint,
                "did:web:tenor.example.test",
            )
            .unwrap(),
        );
        let auth = Server::new(
            pool.clone(),
            APP.into(),
            endpoint.clone(),
            &signing,
            &session,
            fetcher,
            resolver,
        )
        .unwrap()
        .with_private_consent(&endpoint, client.default_target().audience())
        .unwrap()
        .with_member_scene_continuation()
        .unwrap();
        let headers = session_headers(
            &auth,
            &endpoint,
            &endpoint,
            format!("atproto rpc:{}?aud=*", tenor::NSID),
        )
        .await;
        Self {
            state: Arc::new(State { pool, auth, client }),
            headers,
            endpoint,
            reply,
            task,
        }
    }

    async fn send(&self, choice: Option<&str>) -> (StatusCode, Value) {
        let caller = Caller::AppviewSession {
            did: ACTOR.into(),
            handle: "person.example.test".into(),
        };
        let mut body = json!({"actor":ACTOR, "world":WORLD, "action":"list"});
        if let Some(token) = choice {
            body["action"] = json!("select");
            body["choice"] = json!(token);
        }
        let response = handle(
            Arc::clone(&self.state),
            caller,
            Input {
                headers: self.headers.clone(),
                body: serde_json::to_vec(&body).unwrap().into(),
                ..Input::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 8192).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn change_during_wait(&self, choice: Option<&str>, next: (StatusCode, Value)) -> (StatusCode, Value) {
        let mut tx = self.state.pool.begin().await.unwrap();
        let lock = if choice.is_some() {
            "LOCK TABLE service.members_scene_continuations IN ACCESS EXCLUSIVE MODE"
        } else {
            "LOCK TABLE service.members_scene_progress IN ACCESS EXCLUSIVE MODE"
        };
        sqlx::query(lock).execute(&mut *tx).await.unwrap();
        let waiting = async {
            while !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
            )
            .fetch_one(&mut *tx)
            .await
            .unwrap()
            {
                tokio::task::yield_now().await;
            }
        };
        let mut request = Box::pin(self.send(choice));
        tokio::select! {
            result = &mut request => panic!("request finished before the local wait: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(10), waiting) => result.unwrap(),
        }
        self.reply.send(next).unwrap();
        tx.rollback().await.unwrap();
        request.await
    }
}

/// A grant for this RPC alone cannot opt another provider into private play.
/// Accepting the PDS origin without its issuer, or an unpinned tab, leaks labels.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn activity_requires_the_configured_provider_grant_and_displayed_account() {
    let mut fixture = Fixture::new().await;
    fixture.headers.remove("x-motet-account");
    assert_eq!(fixture.send(None).await.0, StatusCode::FORBIDDEN);
    let pds = &fixture.endpoint;
    fixture.headers = session_headers(&fixture.state.auth, pds, pds, "atproto".into()).await;
    assert_eq!(fixture.send(None).await.1["error"], "OAuthSessionRequired");
    let permission = format!("atproto rpc:{}?aud=*", tenor::NSID);
    fixture.headers = session_headers(&fixture.state.auth, pds, "https://elsewhere.test", permission).await;
    assert_eq!(fixture.send(None).await.0, StatusCode::NOT_IMPLEMENTED);
}

/// Rechecking only the browser grant after a slow bookmark lookup leaks the
/// previous label and deadline if the member leaves or a scene refuses readers.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_local_mark_cannot_release_an_entry_after_access_is_lost() {
    let fixture = Fixture::new().await;
    for (reply, expected) in [
        ((StatusCode::OK, page(json!([]))), StatusCode::NOT_FOUND),
        (
            (StatusCode::FORBIDDEN, json!({"error":"Forbidden"})),
            StatusCode::FORBIDDEN,
        ),
    ] {
        fixture.reply.send((StatusCode::OK, visible())).unwrap();
        let (status, body) = fixture.change_during_wait(None, reply).await;
        assert_eq!(status, expected, "{body}");
        assert!(body.get("entries").is_none());
        assert!(!body.to_string().contains(LABEL));
    }
}

/// Activity permission needs no roster grant. Listing even one scene must not
/// select it. A blocked selection must not leave a stale choice or approve it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_an_explicit_still_readable_choice_can_be_offered_for_consent() {
    let fixture = Fixture::new().await;
    let pending = || fixture.state.auth.scene_continuation_status(&fixture.headers);
    let (status, list) = fixture.send(None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["entries"][0]["label"], LABEL);
    assert!(pending().await.unwrap().is_none());
    let choice = Some(list["entries"][0]["choice"].as_str().unwrap());
    let (status, rejected) = fixture
        .change_during_wait(choice, (StatusCode::OK, page(json!([]))))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{rejected}");
    assert!(pending().await.unwrap().is_none());
    fixture.reply.send((StatusCode::OK, visible())).unwrap();
    let (status, reply) = fixture.send(choice).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let selected = pending().await.unwrap().unwrap();
    assert_eq!(reply["pending"], json!(selected));
    assert_eq!(reply["pending"]["status"], "selected");
    assert!(
        fixture
            .state
            .auth
            .begin_scene_use(&fixture.headers, selected.id, SceneUse::Read)
            .await
            .is_err()
    );
    assert_eq!(fixture.send(choice).await.0, StatusCode::CONFLICT);
    assert_eq!(pending().await.unwrap(), Some(selected));
}
