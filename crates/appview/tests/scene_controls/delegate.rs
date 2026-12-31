use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use atproto_identity::key::{KeyType, generate_key};
use atproto_identity::traits::IdentityResolver;
use atproto_space::credential::create_delegation_token;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use motet_appview::auth::pds::Grant;
use motet_appview::auth::store::SessionStore;
use motet_appview::{MIGRATOR, api, writes};
use motet_net::{Fetcher, Policy, identity::DidResolver};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{
    AUTHOR, AuthorPds, Hold, SCENE_COLLECTION, WORLD, assert_dpop, document, nonce_response, pair, procedure,
    service_token, switch_account, test_auth,
};

const ENTRY: &str = "reenterMembersWorld";
const HOST: &str = "did:web:tenor.example";

fn delegation(pds: &AuthorPds, headers: &HeaderMap) -> Response {
    assert_dpop(headers);
    let space = format!("at:space/{WORLD}/group.opensocial.members/self")
        .parse()
        .expect("valid World members Space");
    let token = create_delegation_token(AUTHOR, &space, &pds.key, 60).expect("sign the delegation token");
    nonce_response(json!({"token":token}))
}

#[derive(Default)]
struct Opening {
    waiting: Hold,
    sent: Mutex<Vec<Value>>,
}

impl Opening {
    async fn accept(&self, request: Value) -> Json<Value> {
        self.sent.lock().await.push(request);
        self.waiting.pause().await;
        let scene = "3k5c5oqqa2222";
        let space = format!("at:space/{WORLD}/at.motet.pilot.space.membersScene/{scene}");
        Json(json!({
            "scene":scene, "space":space, "generation":"3k5c5oqqa2224",
            "uri":format!("{space}/{WORLD}/{SCENE_COLLECTION}/{scene}"),
            "cid":atproto_dasl::cid::compute_cid(b"private scene").to_string(),
        }))
    }
}

async fn available(
    pool: &sqlx::PgPool,
    services: Arc<Mutex<Value>>,
    table: Arc<Mutex<Value>>,
    waiting: Arc<Hold>,
    opening: Arc<Opening>,
) -> (axum::Router, String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fixture host");
    let endpoint = format!("http://{}", listener.local_addr().expect("bound host address"));
    let key = generate_key(KeyType::K256Private).expect("generate PDS signing key");
    let world = document(
        WORLD,
        &key,
        &json!([
            {"id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":endpoint}
        ]),
    );
    let host = axum::Router::new()
        .route(&format!("/{WORLD}"), get(move || async move { Json(world) }))
        .route(
            &format!("/{AUTHOR}"),
            get(move |State(pds): State<Arc<AuthorPds>>| async move {
                let services = services.lock().await;
                Json(document(AUTHOR, &pds.key, &services))
            }),
        )
        .route("/xrpc/com.atproto.server.getServiceAuth", get(service_token))
        .route(
            "/xrpc/com.atproto.space.getDelegationToken",
            get(
                move |State(pds): State<Arc<AuthorPds>>, headers: HeaderMap| async move {
                    waiting.pause().await;
                    delegation(&pds, &headers)
                },
            ),
        )
        .route(
            "/xrpc/at.motet.pilot.play.memberOverview",
            post(move || async move { Json(table.lock().await.clone()) }),
        )
        .route(
            "/xrpc/com.atproto.sync.getRepoStatus",
            get(|| async { Json(json!({"did":WORLD,"active":true})) }),
        )
        .route(
            "/xrpc/at.motet.pilot.play.openMembersScene",
            post(move |Json(input): Json<Value>| async move { opening.accept(input).await }),
        )
        .with_state(Arc::new(AuthorPds {
            key,
            posts: Mutex::default(),
            created: super::Hold::default(),
            refreshes: AtomicUsize::new(0),
        }));
    let task = tokio::spawn(async move { axum::serve(listener, host).await.expect("serve fixture host") });
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("loopback fetcher");
    let resolver: Arc<dyn IdentityResolver> = Arc::new(DidResolver::new(fetcher.clone(), &endpoint).without_cache());
    let auth = test_auth(pool, &endpoint, &fetcher, &resolver)
        .with_private_consent(&endpoint, HOST)
        .expect("fixture host accepts private consent")
        .with_member_scene_continuation()
        .expect("private consent enables scene continuation");
    let client = Arc::new(
        writes::client::Client::new(fetcher, Arc::clone(&resolver), &endpoint, HOST).expect("fixture write client"),
    );
    let fallback = motet_xrpc::service_auth::authenticate(resolver, Arc::new(|_| false));
    let state = api::State {
        pool: pool.clone(),
        auth: Arc::clone(&auth),
        client,
    };
    let app = api::router(Arc::new(state), auth.authenticate(fallback))
        .expect("AppView router")
        .merge(auth.router());
    (app, endpoint, task)
}

/// Roster permission alone is not the Scenes duty. Trusting an earlier overview
/// would let an archived World or a revoked delegate through after a slow PDS call.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_a_current_scene_delegate_can_resume_play_without_a_creation_receipt() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let appointed = json!({
        "world": WORLD, "actor":AUTHOR, "owner":false, "archived":false, "duties":["scenes"],
        "details":{"displayName":"The watch","joinPolicy":"invite"}
    });
    let table = Arc::new(Mutex::new(appointed.clone()));
    let waiting = Arc::new(Hold::default());
    let opening = Arc::new(Opening::default());
    let services = Arc::new(Mutex::new(json!([])));
    let (app, endpoint, task) = available(
        &pool,
        Arc::clone(&services),
        Arc::clone(&table),
        Arc::clone(&waiting),
        Arc::clone(&opening),
    )
    .await;
    let cookie = pair(&pool, &store, &endpoint).await;
    let (author, _) = cookie.split_once('.').unwrap();
    let session = store.get_session::<Grant>(author).await.unwrap().unwrap();
    store
        .refresh(author, session.generation, |mut grant: Grant| async move {
            grant.scope = format!(
                "{} rpc:at.motet.pilot.play.openMembersScene?aud={WORLD}%23motet_tenor \
                 space:group.opensocial.members?authority={WORLD}&skey=self&action=read",
                grant.scope,
            );
            Ok::<_, ()>(grant)
        })
        .await
        .unwrap()
        .unwrap();
    let play = json!({"world":WORLD,"resume":"play"});
    let request = || procedure(&app, &cookie, ENTRY, &play);
    let setup = procedure(&app, &cookie, ENTRY, &json!({"world":WORLD})).await;
    assert_eq!(setup.0, StatusCode::NOT_FOUND);
    // The old PDS can still sign valid tokens after an account move. Its key
    // alone cannot establish that it still hosts this account.
    let service = |id: &str, host: &str| json!({"id":id,"type":"AtprotoPersonalDataServer","serviceEndpoint":host});
    let current = service("#atproto_pds", &endpoint);
    let moved = service(&format!("{AUTHOR}#atproto_pds"), "https://elsewhere.test");
    for invalid in [json!([moved]), json!([current, moved])] {
        *services.lock().await = invalid;
        let (status, reply) = request().await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(!reply.to_string().contains(WORLD));
    }
    *services.lock().await = json!([current]);
    assert_eq!(
        request().await,
        (
            StatusCode::OK,
            json!({"did":WORLD,"sceneRead":"membersOnly","access":"member"})
        )
    );
    for (field, value) in [
        ("archived", json!(true)),
        ("duties", json!(["lore"])),
        ("owner", json!(true)),
    ] {
        let change = async {
            table.lock().await[field] = value;
        };
        let (status, reply) = waiting.during(request(), change).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(!reply.to_string().contains(WORLD));
        *table.lock().await = appointed.clone();
    }
    check_receipt_retry(&app, &cookie, &table, &opening).await;
    let (status, reply) = waiting.during(request(), switch_account(&app, &cookie)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!reply.to_string().contains(WORLD));
    task.abort();
}

// Revocation while the World answers must withhold the scene without
// encouraging a fresh attempt. Restoring the duty lets this exact retry through.
async fn check_receipt_retry(app: &axum::Router, cookie: &str, table: &Mutex<Value>, opening: &Opening) {
    let method = "openMembersScene";
    let stage = json!({"action":"stage", "world": WORLD, "title":"The watch", "cast":[]});
    let (status, staged) = procedure(app, cookie, method, &stage).await;
    assert_eq!(status, StatusCode::OK);
    let attempt = staged.get("attempt").expect("staging returned an attempt");
    let command = json!({"action":"open", "attempt":attempt});
    let submit = || procedure(app, cookie, method, &command);
    let revoke = async {
        *table.lock().await.get_mut("duties").expect("appointed duties") = json!([]);
    };
    let (status, reply) = opening.waiting.during(submit(), revoke).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(!reply.to_string().contains(WORLD));
    assert_eq!(submit().await.0, StatusCode::NOT_FOUND);
    assert_eq!(procedure(app, cookie, method, &stage).await.0, StatusCode::NOT_FOUND);
    *table.lock().await.get_mut("duties").expect("revoked duties") = json!(["scenes"]);
    assert_eq!(submit().await.0, StatusCode::OK);
    let sent = std::mem::take(&mut *opening.sent.lock().await);
    let [first, retry] = sent.as_slice() else {
        panic!("expected one request and one retry, got {} requests", sent.len());
    };
    assert_eq!(first, retry);
    assert_eq!(first.get("op"), Some(attempt));
}
