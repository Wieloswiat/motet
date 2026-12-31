use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use motet_lexicons::at_motet_pilot_resumememberroster::NSID;
use tower::ServiceExt as _;

use super::*;

const ROSTER: &str = "did:plc:cccccccccccccccccccccccc";

/// Looking only for an authority in a scope could return a World from a
/// wildcard grant, an owner grant or a different roster than the one approved.
#[test]
fn only_the_exact_roster_approval_can_supply_the_selector() {
    let marker = RosterReturn {
        world: ROSTER.into(),
        generation: 1,
        attempt: Uuid::new_v4(),
    };
    let read = format!("space:{MEMBERS}?authority={ROSTER}&skey=self&action=read");
    let base = SCOPE.replace("blob:image/jpeg ", "");
    let exact = format!("{read} {base}");
    assert!(marker.matches_scope(&config(), &exact));
    for wrong in [
        exact.replace(ROSTER, "*"),
        exact.replace(ROSTER, WORLD),
        exact.replace("skey=self", "skey=*"),
        exact.replace(MEMBERS, SCENE),
        format!("{exact} {read}"),
        format!("{exact} {}", read.replace(ROSTER, WORLD)),
        format!("{base} {}", management_scope(ROSTER)),
        base,
    ] {
        assert!(!marker.matches_scope(&config(), &wrong));
    }
}

/// Reusing the owner's approval would request opening permission at every
/// World, and retaining an earlier grant could allow creation or posting.
#[test]
fn a_scene_delegate_requests_only_opening_and_roster_read_for_one_world() {
    use atproto_oauth::scopes::ScopesSet;

    let target = Target::DelegateOpen(members(ROSTER).unwrap());
    let previous = format!("{SCOPE} {} {}", management_scope(WORLD), config().create);
    let requested = target.scope(&config(), &previous);
    let scopes = ScopesSet::from_scope_string_for(&requested, WORLD);
    assert!(scopes.allows_rpc(OPEN_SCENE, &format!("{ROSTER}#motet_tenor")));
    assert!(!scopes.allows_rpc(OPEN_SCENE, &format!("{WORLD}#motet_tenor")));
    assert!(!scopes.allows_rpc(CREATE_WORLD, &config().tenor_audience.0));
    assert!(!scopes.allows_rpc(CHECK_READER, &format!("{ROSTER}#motet_tenor")));
    assert!(single_space(&requested));
    let read = format!("space:{MEMBERS}?authority={ROSTER}&skey=self&action=read");
    assert!(scope_set(&requested).contains(read.as_str()));
    assert!(!exact_grant(&previous, &requested));
}

async fn resume(router: &axum::Router, cookie: &str, body: &Value, expected: StatusCode) {
    let request = Request::post(format!("/xrpc/{NSID}"))
        .header(header::ORIGIN, CAP_ORIGIN)
        .header(header::COOKIE, format!("{}={cookie}", crate::auth::SESSION_COOKIE))
        .header("X-Motet-Account", WORLD)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(response.status(), expected);
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    if expected == StatusCode::OK {
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"world": ROSTER})
        );
    } else {
        assert!(!std::str::from_utf8(&bytes).unwrap().contains(ROSTER));
    }
}

/// A tab returning from consent must not pick up a newer approval. Even a
/// refresh that preserves the exact scopes must not recreate that callback.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_original_actor_attempt_and_live_session_can_resume_a_roster() {
    let fixture = CreationFixture::new().await;
    let cookie = &fixture.owner;
    let owner = SessionRef::from_cookie(cookie).unwrap();
    let mut current = fixture.store.stable_session::<Grant>(&owner).await.unwrap().unwrap();
    let space = members(ROSTER).unwrap();
    current.grant.scope = format!("{SCOPE} {}", exact_space_read_scope(&space));
    let attempt = Uuid::new_v4();
    let body = json!({"actor": WORLD, "attempt": attempt});
    let other_session = fixture
        .store
        .create_session(&current.grant, Utc::now() + Duration::minutes(5))
        .await
        .unwrap();
    let approved = RosterGrant::approved(&current.grant, &space, attempt, current.generation).unwrap();
    assert!(
        fixture
            .store
            .install_consent(&owner, current.generation, &approved)
            .await
            .unwrap()
    );

    let on = &fixture.on;
    resume(&fixture.off, cookie, &body, StatusCode::NOT_IMPLEMENTED).await;
    resume(on, &other_session, &body, StatusCode::FORBIDDEN).await;
    for (invalid, status) in [
        (json!({"actor": ROSTER, "attempt": attempt}), StatusCode::UNAUTHORIZED),
        (
            json!({"actor": WORLD, "attempt": Uuid::new_v4()}),
            StatusCode::FORBIDDEN,
        ),
        (
            json!({"actor": WORLD, "attempt": attempt, "world": WORLD}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        resume(on, cookie, &invalid, status).await;
    }
    let missing_pin = fixture
        .call(true, "POST", NSID, Some(cookie), Some(CAP_ORIGIN), Some(body.clone()))
        .await;
    assert_eq!(missing_pin.0, StatusCode::UNAUTHORIZED);
    assert_eq!(missing_pin.1[header::CACHE_CONTROL], "private, no-store");
    resume(on, cookie, &body, StatusCode::OK).await;
    sqlx::query("UPDATE service.oauth_sessions SET refreshing = true WHERE id = $1")
        .bind(owner.as_bytes())
        .execute(&fixture.pool)
        .await
        .unwrap();
    resume(on, cookie, &body, StatusCode::UNAUTHORIZED).await;
    sqlx::query("UPDATE service.oauth_sessions SET refreshing = false WHERE id = $1")
        .bind(owner.as_bytes())
        .execute(&fixture.pool)
        .await
        .unwrap();
    resume(on, cookie, &body, StatusCode::OK).await;

    let generation = approved.roster_return.generation;
    let refreshed = fixture
        .store
        .refresh(cookie, generation, |grant: Grant| async move { Ok::<_, ()>(grant) })
        .await
        .unwrap();
    let refreshed = refreshed.expect("same account after refresh");
    resume(on, cookie, &body, StatusCode::FORBIDDEN).await;
    // Switching accounts advances the generation but retains the sealed grant.
    assert!(
        fixture
            .store
            .install_consent(&owner, refreshed.generation, &approved)
            .await
            .unwrap()
    );
    resume(on, cookie, &body, StatusCode::FORBIDDEN).await;
    fixture.store.revoke(cookie).await.unwrap();
    resume(on, cookie, &body, StatusCode::UNAUTHORIZED).await;
}
