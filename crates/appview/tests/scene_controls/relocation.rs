use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{
    AUTHOR, HostReply, WORLD, json_response, procedure, public_scene, published_opening, query_controls,
    successful_procedure,
};

const CAST: &str = "setSceneCast";

// Declaring support on behalf of an old host could commit only the cast
// change. Check the actual public record, not just the error response.
pub(super) async fn check_move(
    app: &axum::Router,
    owner: &str,
    player: &str,
    narrowed: &str,
    tenor: &str,
    mode: &Mutex<HostReply>,
    opened: &Value,
) {
    *mode.lock().await = HostReply::Legacy;
    let (status, controls) = json_response(query_controls(app, Some(owner)).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(controls.get("setCast").and_then(Value::as_bool), Some(true));
    assert!(controls.get("moveScene").is_none());

    let scene = opened.get("scene").and_then(Value::as_str).expect("scene record key");
    let cast_only = json!({
        "world": WORLD, "scene": scene, "op": "take-watch", "cast": [AUTHOR],
        "swapRecord": opened.get("cid").expect("opening receipt CID")
    });
    let cast = successful_procedure(app, owner, CAST, &cast_only).await;
    let before = published_opening(tenor, &cast).await;
    assert_eq!(before.get("location").and_then(Value::as_str), Some("3jzfcijpj2z2a"));
    assert_eq!(before.get("arc").and_then(Value::as_str), Some("3jzfcijpj2z2b"));

    let relocate = |op: &str, cid: &Value, destination: &Value| {
        json!({
            "world": WORLD, "scene": scene, "op": op, "cast": [AUTHOR], "swapRecord": cid, "moveTo": destination
        })
    };
    let cast_cid = cast.get("cid").expect("cast receipt CID");
    let input = relocate("leave-gate", cast_cid, &json!({"location":""}));
    for unsupported in [HostReply::Legacy, HostReply::Disabled] {
        *mode.lock().await = unsupported;
        let (status, error) = procedure(app, owner, CAST, &input).await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(error.get("error").and_then(Value::as_str), Some("SceneMoveUnavailable"));
    }
    *mode.lock().await = HostReply::Current;
    let (status, error) = procedure(app, narrowed, CAST, &input).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(error.get("error").and_then(Value::as_str), Some("OAuthSessionRequired"));
    assert_eq!(procedure(app, player, CAST, &input).await.0, StatusCode::FORBIDDEN);
    let by_name = relocate("leave-gate", cast_cid, &json!({"location":"Gatehouse"}));
    assert_eq!(procedure(app, owner, CAST, &by_name).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(published_opening(tenor, &cast).await, before);

    // A remote conflict after a commit is not the local unsupported-host
    // refusal. Losing that distinction could cause a second move.
    *mode.lock().await = HostReply::HideReceipt;
    let (status, error) = procedure(app, owner, CAST, &input).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{error}");
    assert_eq!(error.get("error").and_then(Value::as_str), Some("UpstreamFailure"));
    let committed = public_scene(tenor, scene).await;
    let mut expected = before;
    expected
        .as_object_mut()
        .expect("published scene object")
        .remove("location");
    assert_eq!(committed.get("value"), Some(&expected));

    *mode.lock().await = HostReply::Legacy;
    let (_, error) = procedure(app, owner, CAST, &input).await;
    assert_eq!(error.get("error").and_then(Value::as_str), Some("SceneMoveUnavailable"));
    *mode.lock().await = HostReply::Current;
    let gate = json!({"location":"3jzfcijpj2z2a", "arc":""});
    let stale = relocate("return-to-gate", cast_cid, &gate);
    let (_, error) = procedure(app, owner, CAST, &stale).await;
    assert_eq!(error.get("error").and_then(Value::as_str), Some("InvalidSwap"));
    let committed_cid = committed.get("cid").expect("published move CID");
    let next = relocate("return-to-gate", committed_cid, &gate);
    let returned = successful_procedure(app, owner, CAST, &next).await;
    let retry = successful_procedure(app, owner, CAST, &input).await;
    assert_eq!(retry.get("cid"), Some(committed_cid));
    let changed = relocate("leave-gate", cast_cid, &json!({"arc":""}));
    assert_eq!(procedure(app, owner, CAST, &changed).await.0, StatusCode::BAD_REQUEST);
    let current = published_opening(tenor, &returned).await;
    assert_eq!(current.get("location").and_then(Value::as_str), Some("3jzfcijpj2z2a"));
    assert!(current.get("arc").is_none());
}
