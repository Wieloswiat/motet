use atproto_record::tid::Tid;
use motet_lexicons::at_motet_pilot_play_scenetools::NSID;

use super::*;

async fn status(owner: &Client, scene: &str) -> Value {
    let body = json!({"actor":OWNER,"world":WORLD,"scene":scene,"membersOnly":false,"action":"status"});
    owner.call(NSID, body).await
}

async fn ask(owner: &Client, scene: &str) -> Value {
    let state = status(owner, scene).await;
    let body = json!({"actor":OWNER,"world":WORLD,"scene":scene,"membersOnly":false,
        "action":"ask","op":Tid::new().to_string(),"target":OWNER,"roll":{"count":2,"sides":6,"modifier":1},
        "sceneCid":state.get("sceneCid").expect("current scene"),
        "revision":state.get("revision").expect("tools revision")});
    let asked = owner.call(NSID, body).await;
    let id = asked.pointer("/prompts/0/prompt").expect("new prompt");
    let roll = asked.pointer("/prompts/0/roll").expect("requested dice");
    let mut answer = public_edits::original(scene);
    let fields = answer.as_object_mut().expect("post object");
    fields.insert("rollPrompt".into(), id.clone());
    fields.insert("roll".into(), roll.clone());
    answer
}

/// A replacement during PDS read-back must win even if it asks for the
/// same dice. Catches checking the prompt before entering the writer.
#[tokio::test]
async fn only_the_current_request_can_spend_a_turn() {
    let gate = Gate::new();
    let fixture = Fixture::new(Some(gate.clone())).await;
    let owner = fixture.client(OWNER);
    let opened = owner.open_ordered().await;
    let scene = opened["scene"].as_str().unwrap();
    let turn = owner.turn(scene).await;
    let first = ask(&owner, scene).await;
    let key = Tid::new().to_string();
    let version = fixture.records.version(OWNER, &key, &first);
    let stale = json!({"world":WORLD,"post":version,"op":"stale"});
    let other = owner.clone();
    let mut waiting = tokio::spawn(async move { other.call(METHOD, stale).await });
    tokio::select! {
        () = gate.entered.notified() => {},
        result = &mut waiting => panic!("returned before read-back: {result:?}"),
    }
    let answer = ask(&owner, scene).await;
    assert_ne!(first["rollPrompt"], answer["rollPrompt"]);
    gate.release.notify_one();
    assert_eq!(waiting.await.unwrap()["status"], "refused");
    let mut wrong = answer.clone();
    wrong["roll"]["modifier"] = 0.into();
    let mut absent = answer.clone();
    absent.as_object_mut().unwrap().remove("roll");
    let mut forged = answer.clone();
    forged["npc"] = json!({"author":OWNER,"controller":OWNER,"name":"Keeper","card":Tid::new().to_string(),
        "cid":version.cid,"grant":Tid::new().to_string()});
    for (op, value) in [("wrong", wrong), ("absent", absent), ("forged", forged)] {
        let post = fixture.records.version(OWNER, &key, &value);
        let result = owner.call(METHOD, json!({"world":WORLD,"post":post,"op":op})).await;
        assert_eq!(result["status"], "refused", "{op}: {result}");
    }
    assert_eq!(
        status(&owner, scene).await["prompts"][0]["prompt"],
        answer["rollPrompt"]
    );
    assert_eq!(owner.turn(scene).await, turn);
    assert_eq!(fixture.drain().await, (0, 0));
    let post = fixture.records.version(OWNER, &key, &answer);
    let applied = owner
        .call(METHOD, json!({"world":WORLD,"post":post,"op":"answer"}))
        .await;
    assert_eq!(applied["status"], "admitted");
    assert_eq!(status(&owner, scene).await["prompts"], json!([]));
    assert_eq!(owner.turn(scene).await["current"], ALICE);
}

/// Matching dice alone must not answer a prompt. Catches spending a second
/// request on retry, edit or replay after a crash before publication.
#[tokio::test]
async fn only_an_explicit_first_admission_consumes_and_publishes_the_prompt() {
    let fixture = Fixture::new(None).await;
    let owner = fixture.client(OWNER);
    let opened = owner.open_ordered().await;
    let scene = opened["scene"].as_str().unwrap();
    let answer = ask(&owner, scene).await;
    let mut ordinary = answer.clone();
    ordinary.as_object_mut().unwrap().remove("rollPrompt");
    let other = fixture.records.version(OWNER, &Tid::new().to_string(), &ordinary);
    let request = json!({"world":WORLD,"post":other,"op":"ordinary"});
    assert_eq!(owner.call(METHOD, request).await["status"], "admitted");
    assert_eq!(
        status(&owner, scene).await["prompts"][0]["prompt"],
        answer["rollPrompt"]
    );
    let key = Tid::new().to_string();
    let post = fixture.records.version(OWNER, &key, &answer);
    let auto = Request {
        op: OperationId::new(format!("{OWNER}/answer")),
        world: Did::new(WORLD),
        post: post.clone(),
        replaces: None,
    };
    let result = admission::admit(&fixture.handle, &fixture.records, auto.clone())
        .await
        .unwrap();
    assert!(matches!(result, Decision::Decided(Ok(Outcome::Admitted(_)))));
    assert_eq!(status(&owner, scene).await["prompts"], json!([]));
    let next = ask(&owner, scene).await;
    let store = Arc::clone(&fixture.store);
    drop(owner);
    drop(fixture);

    let fixture = Fixture::open(store, None, false).await;
    let owner = fixture.client(OWNER);
    assert_eq!(
        admission::admit(&fixture.handle, &fixture.records, auto).await.unwrap(),
        result
    );
    let retry = owner
        .call(METHOD, json!({"world":WORLD,"post":post,"op":"answer"}))
        .await;
    assert_eq!(retry["status"], "admitted");
    assert_eq!(fixture.drain().await, (2, 0));
    let (_, unprompted) = fixture.publication(&other).await;
    assert!(unprompted.get("rollPrompt").is_none());
    let (previous, admission) = fixture.publication(&post).await;
    assert_eq!(admission["rollPrompt"], answer["rollPrompt"]);
    assert_eq!(admission["roll"]["faces"].as_array().unwrap().len(), 2);
    let corrected = public_edits::correction(&answer, &previous);
    let mut switched = corrected.clone();
    switched["rollPrompt"] = next["rollPrompt"].clone();
    let mut edit = json!({"world":WORLD,"post":fixture.records.version(OWNER, &key, &switched),"op":"edit",
        "previousPost":answer,"replaces":post.cid,"previousAdmission":previous});
    assert_eq!(
        send(&owner, edit.clone(), &token(&owner, WORLD, METHOD)).await.0,
        StatusCode::BAD_REQUEST
    );
    let updated = fixture.records.version(OWNER, &key, &corrected);
    edit["post"] = json!(updated);
    assert_eq!(owner.call(METHOD, edit).await, retry);
    assert_eq!(fixture.drain().await, (1, 0));
    let (_, edited) = fixture.publication(&updated).await;
    assert_eq!(edited["previousAdmission"], json!(previous));
    assert!(edited.get("rollPrompt").is_none() && edited.get("roll").is_none());
    assert_eq!(status(&owner, scene).await["prompts"][0]["prompt"], next["rollPrompt"]);
}
