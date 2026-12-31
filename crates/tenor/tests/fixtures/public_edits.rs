//! Public edits must be safe even when the author bypasses the AppView.

use atproto_record::tid::Tid;
use motet_rules::world::ReadBack;

use super::*;

pub(super) fn original(scene: &str) -> Value {
    json!({"$type":"at.motet.pilot.post","world":WORLD,"scene":scene,"register":"in-character",
        "createdAt":"2026-10-26T00:00:00Z","body":"We turn left."})
}

pub(super) fn correction(original: &Value, previous: &StrongRef) -> Value {
    let mut corrected = original.as_object().expect("post is an object").clone();
    corrected.remove("roll");
    corrected.insert("body".into(), "We turn right.".into());
    corrected.insert("previousAdmission".into(), json!(previous));
    Value::Object(corrected)
}

impl AuthorRepos {
    pub(super) fn version(&self, did: &str, key: &str, value: &Value) -> StrongRef {
        let bytes = repo::record_from_json(value).expect("valid author record");
        let version = StrongRef::new(
            post(did, key).uri,
            Cid::new(atproto_dasl::cid::compute_cid(&bytes).to_string()),
        );
        let verified = Fetched::public_post(&version, value.clone()).expect("valid author version");
        self.posts
            .lock()
            .expect("author repo lock")
            .insert(version.uri.clone(), verified);
        version
    }
}

impl Fixture {
    pub(super) async fn publication(&self, post: &StrongRef) -> (StrongRef, Value) {
        let world = Did::new(WORLD);
        let reader = self.handle.reader();
        let read = async |key: &[u8]| reader.get(key).await.expect("read from the open shard");
        let latest = read(&keys::publication_latest(&world, &post.uri))
            .await
            .expect("published post has a latest receipt");
        let index = u64::from_be_bytes(latest.as_ref().try_into().expect("eight-byte publication index"));
        let receipt = read(&keys::publication(index))
            .await
            .expect("index points to a receipt");
        let receipt: publication::Receipt = serde_json::from_slice(&receipt).expect("valid publication receipt");
        let cid = read(&keys::repo_record(&world, "at.motet.pilot.admission", &receipt.rkey))
            .await
            .expect("receipt names a published admission");
        let bytes = read(&keys::block(&world, &cid))
            .await
            .expect("repo stores the admission block");
        let value = atproto_dasl::from_slice_to_json(&bytes).expect("valid admission record");
        assert_eq!(value.get("post"), Some(&json!(post)));
        let pin = StrongRef::new(
            RecordUri::new(receipt.record.uri),
            Cid::new(atproto_dasl::cid::compute_cid(&bytes).to_string()),
        );
        (pin, value)
    }
}

async fn invalid(client: &Client, request: Value) {
    let (status, error) = send(client, request, &token(client, WORLD, METHOD)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error.get("error").and_then(Value::as_str), Some("InvalidRequest"));
}

/// The author can change the prose, not the speaker, recipients, roll or
/// extensions. Catches trusting a browser comparison or hashing a typed subset.
#[tokio::test]
async fn only_prose_changes_and_restart_cannot_reroll_or_duplicate_the_edit() {
    let fixture = Fixture::new(None).await;
    let alice = fixture.client(ALICE);
    let key = Tid::new().to_string();
    let mut old = original("scene");
    old["extension"] = json!({"future": true});
    old["labels"] = json!({"values":[{"val":"spoiler"}]});
    old["roll"] = json!({"count":2,"sides":6,"modifier":0});
    old["mentions"] = json!([OWNER]);
    old["images"] = json!([{"alt":"A map", "image":{"$type":"blob","mimeType":"image/jpeg","size":3,
        "ref":{"$link":atproto_dasl::cid::compute_raw_cid(b"map").to_string()}}}]);
    let first = fixture.records.version(ALICE, &key, &old);
    let place = alice
        .call(METHOD, json!({"world":WORLD,"op":"original","post":first}))
        .await;
    assert_eq!(place["status"], "admitted");
    assert_eq!(fixture.drain().await, (1, 0));
    let (previous, admission) = fixture.publication(&first).await;
    assert_eq!(admission["roll"]["faces"].as_array().unwrap().len(), 2);
    let corrected = correction(&old, &previous);
    let mut edit =
        json!({"world":WORLD,"op":"edit","previousAdmission":previous,"previousPost":old,"replaces":first.cid});
    for (field, changed) in [
        ("register", json!("out-of-character")),
        (
            "character",
            json!(format!("at://{ALICE}/at.motet.pilot.character/{}", Tid::new())),
        ),
        ("createdAt", json!("2026-10-27T00:00:00Z")),
        ("reply", json!(first)),
        ("extension", json!({"future":false})),
        ("labels", json!({"values":[]})),
        ("roll", old["roll"].clone()),
        ("mentions", json!([BOB])),
    ] {
        let mut altered = corrected.clone();
        altered[field] = changed;
        edit["post"] = json!(fixture.records.version(ALICE, &key, &altered));
        invalid(&alice, edit.clone()).await;
    }
    let mut altered = corrected.clone();
    altered["images"][0]["alt"] = "No map".into();
    edit["post"] = json!(fixture.records.version(ALICE, &key, &altered));
    invalid(&alice, edit.clone()).await;

    let updated = fixture.records.version(ALICE, &key, &corrected);
    edit["post"] = json!(updated);
    invalid(
        &alice,
        json!({"world":WORLD,"op":"downgrade","post":updated,"replaces":first.cid}),
    )
    .await;
    invalid(&alice, json!({"world":WORLD,"op":"create","post":updated})).await;
    let mut forged = edit.clone();
    forged["previousPost"]["body"] = "Not what I wrote".into();
    invalid(&alice, forged.clone()).await;
    fixture.cast("remove-recipient", &[ALICE]).await;
    assert_eq!(alice.call(METHOD, edit.clone()).await, place);
    let store = Arc::clone(&fixture.store);
    drop(alice);
    drop(fixture);

    // Lose the response and restart before the publication worker runs.
    let fixture = Fixture::open(store, None, false).await;
    let alice = fixture.client(ALICE);
    assert_eq!(alice.call(METHOD, edit.clone()).await, place);
    invalid(&alice, forged).await;
    let mut changed = edit;
    changed["previousAdmission"]["cid"] = json!(updated.cid);
    invalid(&alice, changed).await;
    invalid(
        &alice,
        json!({"world":WORLD,"op":"edit","post":updated,"replaces":first.cid}),
    )
    .await;
    assert_eq!(fixture.drain().await, (1, 0));
    let (_, published) = fixture.publication(&updated).await;
    assert_eq!(published["place"], admission["place"]);
    assert_eq!(published["previousAdmission"], json!(previous));
    assert_eq!(published["replaces"], first.cid.as_str());
    assert!(published.get("roll").is_none());
    assert_eq!(fixture.published_admissions().await, 2);
}

/// The same author post bytes can appear twice at one place. Catches checking
/// only `replaces`, or reading the latest admission before a competing write.
#[tokio::test]
async fn only_the_current_admission_can_be_replaced_and_only_once() {
    let gate = Gate::new();
    gate.first.store(false, Ordering::SeqCst);
    let fixture = Fixture::new(Some(gate.clone())).await;
    let alice = fixture.client(ALICE);
    let key = Tid::new().to_string();
    let old = original("scene");
    let first = fixture.records.version(ALICE, &key, &old);
    let place = alice
        .call(METHOD, json!({"world":WORLD,"op":"original","post":first}))
        .await;
    assert_eq!(place["status"], "admitted");
    assert_eq!(fixture.drain().await, (1, 0));
    let (stale, _) = fixture.publication(&first).await;

    // Replay two older commands whose posts did not have previousAdmission.
    let b = post(ALICE, &key);
    for (op, version, prior) in [("b", &b, &first), ("a", &first, &b)] {
        fixture
            .handle
            .submit(Entry::Apply {
                world: Did::new(WORLD),
                op: OperationId::new(format!("{ALICE}/{op}")),
                command: Command::Admit {
                    post: ReadBack {
                        post: version.clone(),
                        author: Did::new(ALICE),
                        scene: SceneId::new("scene"),
                    },
                    replaces: Some(prior.cid.clone()),
                },
            })
            .await
            .unwrap()
            .unwrap();
        let legacy = json!({"world":WORLD,"op":op,"post":version,"replaces":prior.cid});
        assert_eq!(alice.call(METHOD, legacy).await, place);
    }
    assert_eq!(fixture.drain().await, (2, 0));
    let (current, _) = fixture.publication(&first).await;
    assert_ne!(stale.uri, current.uri);
    let submit = |op: &str, previous: &StrongRef| {
        let mut corrected = correction(&old, previous);
        corrected["body"] = op.into();
        let version = fixture.records.version(ALICE, &key, &corrected);
        json!({"world":WORLD,"post":version,"op":op,"replaces":first.cid,
            "previousPost":old,"previousAdmission":previous})
    };
    let refused = json!({"status":"refused","reason":"StaleEdit"});
    assert_eq!(alice.call(METHOD, submit("stale", &stale)).await, refused);
    gate.first.store(true, Ordering::SeqCst);
    let slower = submit("slow", &current);
    let other = alice.clone();
    let mut waiting = tokio::spawn(async move { other.call(METHOD, slower).await });
    tokio::select! {
        () = gate.entered.notified() => {},
        result = &mut waiting => panic!("edit returned before read-back: {result:?}"),
    }
    assert_eq!(alice.call(METHOD, submit("winner", &current)).await, place);
    gate.release.notify_one();
    assert_eq!(waiting.await.unwrap(), refused);
    assert_eq!(fixture.drain().await, (1, 0));
}

/// An independent client cannot notify outsiders or answer a version the World
/// never admitted. Checking only on the composer would allow both requests.
#[tokio::test]
async fn new_posts_can_only_address_current_scene_targets() {
    let fixture = Fixture::new(None).await;
    let alice = fixture.client(ALICE);
    let key = Tid::new().to_string();
    let mut value = original("scene");
    let request = |value: &Value| {
        let version = fixture.records.version(ALICE, &key, value);
        json!({"world":WORLD,"op":"reply","post":version})
    };
    for recipients in [json!([BOB]), json!([OWNER, OWNER]), json!([ALICE])] {
        value["mentions"] = recipients;
        invalid(&alice, request(&value)).await;
    }
    value["mentions"] = json!([OWNER]);
    value["reply"] = json!(post(ALICE, "one"));
    invalid(&alice, request(&value)).await;
    assert_eq!(
        alice.call(METHOD, body(ALICE, "one", "first")).await["status"],
        "admitted"
    );
    assert_eq!(alice.call(METHOD, request(&value)).await["status"], "admitted");
}
