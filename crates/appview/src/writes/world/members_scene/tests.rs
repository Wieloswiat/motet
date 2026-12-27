use chrono::{Duration, Utc};
use futures::future::join_all;
use sqlx::PgPool;

use super::super::{client_error, service_token_error};
use super::store::Error;
use super::*;
use crate::auth::pds::PdsError;
use crate::auth::store::SessionStore;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const ACTOR: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const CAST: &str = "did:plc:cccccccccccccccccccccccc";
const ENDPOINT: &str = "https://tenor.example.com/";
const PROVIDER: &str = "https://pds.example.com";
const SCENE: &str = "3k5c5oqqa2222";
const GENERATION: &str = "3k5c5oqqa2224";
const TITLE: &str = "Private fixture opening";

fn draft() -> Draft {
    validate_draft(Draft {
        world: WORLD.into(),
        title: TITLE.into(),
        directory_label: None,
        cast: vec![CAST.into()],
        turn_days: None,
        member_characters: Vec::new(),
    })
    .expect("fixture draft")
}

/// A byte-only check let long ASCII titles reach review even though the
/// signed scene would fail. Counting code points rejects valid joined emoji.
#[tokio::test]
async fn staged_and_retried_titles_fit_the_signed_scene_without_truncation() {
    async fn dispatch(draft: &Draft) -> Result<Value, XrpcError> {
        OpenRequest {
            op: Uuid::now_v7(),
            draft,
        }
        .into_body(async { panic!("a plain opening needs no controls") })
        .await
    }

    // Each joined emoji is one grapheme and ten bytes. An accent adds only bytes.
    let limit = "🐈‍⬛".repeat(120);
    for title in ["a".repeat(121), format!("{limit}\u{301}")] {
        let old_attempt = Draft { title, ..draft() };
        assert!(matches!(
            dispatch(&old_attempt).await,
            Err(XrpcError::InvalidRequest(_))
        ));
        assert!(matches!(validate_draft(old_attempt), Err(XrpcError::InvalidRequest(_))));
    }
    let staged = validate_draft(Draft {
        title: format!(" {limit} "),
        ..draft()
    })
    .unwrap();
    assert_eq!(dispatch(&staged).await.unwrap()["title"], limit);
}

/// Resuming a private opening cannot silently publish the title as a label,
/// accept hidden controls, or add a new label after staging.
#[test]
fn only_an_explicit_valid_label_reaches_the_host() {
    let attempt = Uuid::now_v7();
    let stage = json!({"action":"stage", "world": WORLD, "title": TITLE, "cast": []});
    let request = |body| -> Result<_, XrpcError> {
        let Action::Stage(draft) = serde_json::from_value(body).unwrap() else {
            panic!("expected a stage");
        };
        let draft = validate_draft(draft)?;
        let wire = OpenRequest {
            op: attempt,
            draft: &draft,
        };
        Ok(serde_json::to_value(wire).unwrap())
    };
    let legacy = request(stage.clone()).unwrap();
    assert!(legacy.get("directoryLabel").is_none());
    assert!(legacy.get("memberCharacters").is_none());
    for invalid in [String::new(), " padded".into(), "new\nline".into(), "a".repeat(81)] {
        let mut bad = stage.clone();
        bad["directoryLabel"] = invalid.into();
        assert!(request(bad).is_err());
    }
    let mut valid = stage;
    let label = "🌙".repeat(80);
    valid["directoryLabel"] = json!(label);
    assert_eq!(request(valid).unwrap()["directoryLabel"], label);
    let replay = json!({"action":"open", "attempt":attempt, "directoryLabel": "new"});
    assert!(serde_json::from_value::<Action>(replay).is_err());
}

/// Sorting the staged cast changes whose turn comes next. A missing
/// private capability must not silently open a free scene on an older host.
#[tokio::test]
async fn ordered_opening_preserves_the_selected_players_and_requires_private_support() {
    let op = Uuid::now_v7();
    let cast = json!(["did:plc:zzzzzzzzzzzzzzzzzzzzzzzz", CAST]);
    let stage = |days, players: &Value| {
        let form = json!({
            "action": "stage", "world": WORLD, "title": TITLE, "cast": players, "turnDays": days,
        });
        let Action::Stage(draft) = serde_json::from_value(form).ok()? else {
            return None;
        };
        validate_draft(draft).ok()
    };
    for invalid in [Value::Null, json!(5), json!("7")] {
        assert!(stage(invalid, &cast).is_none());
    }
    assert!(stage(json!(3), &json!([CAST, CAST])).is_none());
    assert!(serde_json::from_value::<Action>(json!({"action":"open", "attempt":op, "turnDays":7})).is_err());

    for days in [3, 7, 14] {
        let draft = stage(json!(days), &cast).unwrap();
        let open = || OpenRequest { op, draft: &draft };
        let mut controls = json!({"setCast":true, "close":true, "orderedTurns":true, "memberCharacterCast":true});
        let unsupported = open()
            .into_body(async { Ok(serde_json::from_value(controls.clone()).unwrap()) })
            .await;
        assert!(matches!(
            unsupported,
            Err(XrpcError::Protocol {
                name: "NotSupported",
                ..
            })
        ));
        controls["memberOrderedTurns"] = json!(true);
        let body = open()
            .into_body(async { Ok(serde_json::from_value(controls).unwrap()) })
            .await
            .unwrap();
        assert_eq!(
            body,
            json!({"op":op, "world":WORLD, "title":TITLE, "cast":cast, "turnDays":days})
        );
    }
}

/// A stale or ambiguous selection must not turn into a different character on dispatch.
#[test]
fn a_scene_attempt_binds_distinct_cards_and_their_exact_revisions() {
    let card = json!({"id": SCENE, "revision": GENERATION});
    let stage = |cards| {
        let action = json!({"action":"stage", "world": WORLD, "title": TITLE, "cast": [], "memberCharacters": cards});
        let Action::Stage(draft) = serde_json::from_value(action).ok()? else {
            return None;
        };
        validate_draft(draft).ok()
    };
    let draft = stage(json!([card])).expect("one exact character");
    let op = Uuid::now_v7();
    let wire = serde_json::to_value(OpenRequest { op, draft: &draft }).unwrap();
    assert_eq!(wire["memberCharacters"], json!([card]));
    for invalid in [
        json!([card, {"id": SCENE, "revision": SCENE}]),
        json!([{"id": SCENE, "revision": "latest"}]),
        json!([{"id": SCENE, "revision": GENERATION, "author": ACTOR}]),
        json!([{"id": "at://public", "revision": GENERATION}]),
        json!(null),
    ] {
        assert!(stage(invalid).is_none());
    }
    let replay = json!({"action":"open", "attempt":op, "memberCharacters": []});
    assert!(serde_json::from_value::<Action>(replay).is_err());
}

/// After a lost reply, retrying against an older tenor must not turn a
/// restricted scene into one with free narration, even if public casting works.
#[tokio::test]
async fn only_current_private_cast_support_allows_sending_assignments() {
    let op = Uuid::now_v7();
    let plain = draft();
    let body = OpenRequest { op, draft: &plain }
        .into_body(async { panic!("a plain opening must not need the optional controls scope") })
        .await
        .unwrap();
    assert_eq!(body, json!({"op":op, "world":WORLD, "title":TITLE, "cast":[CAST]}));

    let cards = json!([{"id":SCENE, "revision":GENERATION}]);
    let assigned = Draft {
        member_characters: serde_json::from_value(cards.clone()).unwrap(),
        ..plain
    };
    let request = || OpenRequest { op, draft: &assigned };
    let supported = || async {
        Ok(serde_json::from_value(json!({"setCast":false, "close":false, "memberCharacterCast":true})).unwrap())
    };
    let sent = request().into_body(supported()).await.unwrap();
    assert_eq!(sent["memberCharacters"], cards);
    for reply in [
        json!({"setCast":true, "close":true, "characterCast":true}),
        json!({"setCast":true, "close":true, "characterCast":true, "memberCharacterCast":false}),
    ] {
        let result = request()
            .into_body(async { Ok(serde_json::from_value(reply).unwrap()) })
            .await;
        assert!(matches!(
            result,
            Err(XrpcError::Protocol {
                name: "NotSupported",
                ..
            })
        ));
    }
    for error in [ClientError::NotFound, ClientError::Conflict, ClientError::Upstream] {
        let result = request().into_body(async { Err(client_error(error)) }).await;
        assert_eq!(result, Err(upstream()));
    }
    let denied = request()
        .into_body(async { Err(client_error(ClientError::Forbidden)) })
        .await;
    assert_eq!(denied, Err(forbidden()));
    let missing = service_token_error(PdsError::Status(StatusCode::FORBIDDEN));
    let result = request().into_body(async { Err(missing) }).await;
    assert!(matches!(
        result,
        Err(XrpcError::Protocol {
            name: "OAuthSessionRequired",
            ..
        })
    ));
    assert_eq!(request().into_body(supported()).await.unwrap(), sent);
}

fn binding(session: SessionRef) -> Binding<'static> {
    Binding {
        actor: ACTOR,
        provider: PROVIDER,
        session,
    }
}

async fn session(vault: &SessionStore, expiry: chrono::DateTime<Utc>) -> SessionRef {
    let cookie = vault
        .create_session(&json!({"did":ACTOR}), expiry)
        .await
        .expect("test browser session");
    SessionRef::from_cookie(&cookie).expect("sealed fixture cookie")
}

async fn peer(pool: &PgPool) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("peer AppView pool")
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn concurrent_staging_cannot_overrun_one_sessions_quota() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let replica = peer(&pool).await;
    let vault = SessionStore::new(pool.clone(), [17; 32]);
    let original = binding(session(&vault, Utc::now() + Duration::hours(2)).await);
    let results = join_all((0..16).map(|index| {
        let pool = if index % 2 == 0 { &pool } else { &replica };
        let store = Journal { pool, seal: &vault };
        let original = &original;
        async move { store.stage(original, draft(), ENDPOINT.into()).await }
    }))
    .await;
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 8);
    assert!(
        results
            .into_iter()
            .filter_map(Result::err)
            .all(|error| matches!(error, Error::Quota))
    );
    let other = binding(session(&vault, Utc::now() + Duration::hours(2)).await);
    let other_store = Journal {
        pool: &replica,
        seal: &vault,
    };
    other_store
        .stage(&other, draft(), ENDPOINT.into())
        .await
        .expect("limits are per cookie, not per actor");
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_dispatched_intent_is_immutable_and_replayable_only_until_its_original_session_expires() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let replica = peer(&pool).await;
    let vault = SessionStore::new(pool.clone(), [23; 32]);
    let source = Journal {
        pool: &pool,
        seal: &vault,
    };
    let observer = Journal {
        pool: &replica,
        seal: &vault,
    };
    let expiry = Utc::now() + Duration::hours(2);
    let original = binding(session(&vault, expiry).await);
    let replacement = binding(session(&vault, expiry).await);
    let label = "The midnight train";
    // A full cast with roles exceeded the old sealed-intent limit.
    let cast: Vec<_> = (0..99)
        .rev()
        .map(|id| format!("did:web:member{id:02}.example.com"))
        .collect();
    let cards: Vec<_> = (0..100)
        .map(|id| json!({"id": Tid::from_parts(id, 1).encode(), "revision": GENERATION}))
        .collect();
    let labeled = serde_json::from_value(json!({
        "world": WORLD, "title": TITLE, "cast": cast, "directoryLabel": label, "memberCharacters": cards, "turnDays": 7,
    }))
    .unwrap();
    let attempt = source
        .stage(&original, validate_draft(labeled).unwrap(), ENDPOINT.into())
        .await
        .expect("stage immutable scene intent");
    assert!(matches!(
        observer.load(&replacement, attempt).await,
        Err(Error::Unavailable)
    ));
    source
        .begin_dispatch(original.session, attempt)
        .await
        .expect("possible write");
    observer
        .begin_dispatch(original.session, attempt)
        .await
        .expect("replay after losing response");
    let restored = observer
        .load(&original, attempt)
        .await
        .expect("the exact draft survives a different AppView");
    let request = OpenRequest {
        op: attempt,
        draft: &restored.draft,
    };
    assert_eq!(
        serde_json::to_value(request).expect("wire request"),
        json!({"world": WORLD, "title": TITLE, "cast": cast, "directoryLabel": label,
            "memberCharacters": cards, "turnDays": 7, "op": attempt})
    );
    assert!(matches!(
        observer.begin_dispatch(replacement.session, attempt).await,
        Err(Error::Unavailable)
    ));
    let (preserved, sealed): (bool, Vec<u8>) = sqlx::query_as(
        "SELECT attempted AND expires_at = session_expires_at, sealed FROM service.members_scene_open_attempts WHERE id = $1",
    ).bind(attempt).fetch_one(&pool).await.expect("retained attempt");
    assert!(preserved);
    for text in [TITLE, label, GENERATION] {
        assert!(!sealed.windows(text.len()).any(|window| window == text.as_bytes()));
    }
    let abandoned = source
        .stage(&original, draft(), ENDPOINT.into())
        .await
        .expect("separate unsubmitted stage");
    sqlx::query("UPDATE service.members_scene_open_attempts SET expires_at = clock_timestamp() - interval '1 minute' WHERE id = $1")
        .bind(abandoned).execute(&pool).await.expect("expire unsubmitted stage");
    assert!(matches!(
        observer.begin_dispatch(original.session, abandoned).await,
        Err(Error::Unavailable)
    ));
    observer
        .stage(&original, draft(), ENDPOINT.into())
        .await
        .expect("trigger bounded expiry cleanup");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM service.members_scene_open_attempts WHERE id = $1)")
            .bind(abandoned)
            .fetch_one(&pool)
            .await
            .expect("expired row lookup");
    assert!(!exists);
    assert!(
        observer.load(&original, attempt).await.is_ok(),
        "cleanup cannot discard the still-live attempt"
    );
    sqlx::query("UPDATE service.members_scene_open_attempts SET expires_at = clock_timestamp() - interval '1 minute' WHERE id = $1")
        .bind(attempt).execute(&pool).await.expect("advance beyond original session deadline");
    assert!(matches!(
        observer.begin_dispatch(original.session, attempt).await,
        Err(Error::Unavailable)
    ));
}

#[test]
fn a_receipt_cannot_substitute_a_public_or_differently_scoped_record() {
    let raw = format!("at:space/{WORLD}/{MEMBERS_SCENE}/{SCENE}");
    let expected = format!("{raw}/{WORLD}/{SCENE_COLLECTION}/{SCENE}");
    let cid = atproto_dasl::compute_cid_from_json(&json!({"title": TITLE})).expect("fixture CID");
    let mut opened = Opened {
        scene: SCENE.into(),
        space: raw,
        generation: GENERATION.into(),
        uri: expected.clone(),
        cid: cid.to_string(),
    };
    assert!(opened.validate(WORLD).is_ok());
    for wrong in [
        format!("at://{WORLD}/{SCENE_COLLECTION}/{SCENE}"),
        expected.replace(WORLD, CAST),
        expected.replace(
            &format!("/{WORLD}/{SCENE_COLLECTION}/"),
            &format!("/{CAST}/{SCENE_COLLECTION}/"),
        ),
        expected.replace(SCENE_COLLECTION, "at.motet.pilot.post"),
        format!("{expected}extra"),
    ] {
        opened.uri = wrong;
        assert!(opened.validate(WORLD).is_err());
    }
    opened.uri = expected;
    opened.generation = "self".into();
    assert!(opened.validate(WORLD).is_err());
    opened.generation = GENERATION.into();
    opened.cid = "wrong".into();
    assert!(opened.validate(WORLD).is_err());
}

/// The trusted continuation must pin the independently allocated generation and original session
/// without adding either internal state or a capability to the wire reply.
#[test]
fn a_validated_open_yields_only_its_original_scene_selection() {
    let raw = format!("at:space/{WORLD}/{MEMBERS_SCENE}/{SCENE}");
    let uri = format!("{raw}/{WORLD}/{SCENE_COLLECTION}/{SCENE}");
    let cid = atproto_dasl::compute_cid_from_json(&json!({"title": TITLE})).expect("fixture CID");
    let wire = json!({"scene": SCENE, "space": raw, "generation": GENERATION, "uri": uri, "cid": cid.to_string()});
    let body: Opened = serde_json::from_value(wire.clone()).expect("receipt payload");
    let (space, generation) = body
        .validate(WORLD)
        .expect("validated reply from the trusted producer fixture");
    let session = SessionRef::from_db(&[17; 32]).expect("fixture opener session");
    let observed = Instant::now();
    let receipt = ValidatedOpened {
        body,
        session,
        space,
        generation,
        observed,
    };
    let (output, selection) = receipt.into_parts();
    // The owner can still be writing half an hour after opening the scene.
    assert!(selection.deadline() > observed + std::time::Duration::from_mins(30));
    assert_eq!(serde_json::to_value(output).expect("same wire shape"), wire);
    let (bound, target, expected_generation) = selection.consent_target().expect("fresh opaque selection");
    assert_eq!(bound, session);
    assert_eq!(target.space_did, WORLD);
    assert_eq!(target.space_key.as_str(), SCENE);
    assert_eq!(expected_generation.map(|tid| tid.encode()), Some(GENERATION.to_owned()));
}
