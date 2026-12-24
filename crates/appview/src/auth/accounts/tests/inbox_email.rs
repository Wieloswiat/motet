mod flow;

use std::sync::Mutex;

use super::*;
use crate::auth::inbox_email::Mailer;

const MAILBOX: &str = "player@inbox.test";

#[derive(Default)]
struct LostAcknowledgment(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl Mailer for LostAcknowledgment {
    async fn verify(&self, address: &str, code: &str) -> Result<(), ()> {
        assert_eq!(address, MAILBOX);
        self.0.lock().unwrap().push(code.to_owned());
        Err(())
    }

    async fn remind(&self, _: &str) -> Result<(), ()> {
        panic!("a consent request cannot trigger a reminder")
    }
}

async fn submit(server: &Arc<Server>, headers: HeaderMap, input: Value) -> Response {
    let mut request = Request::post("/oauth/inbox-email")
        .body(Body::from(input.to_string()))
        .unwrap();
    *request.headers_mut() = headers;
    request
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let reply = server.router().oneshot(request).await.unwrap();
    assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!reply.headers().contains_key(header::SET_COOKIE));
    reply
}

/// The inbox address is separate from the login address. A stale page or a
/// cross-origin request must not be able to send a verification email.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_selected_browser_can_request_a_code() {
    let mut server = setup().await;
    let sink = Arc::new(LostAcknowledgment::default());
    let mail = Arc::clone(&sink);
    Arc::get_mut(&mut server).unwrap().mail = Some(mail);
    let first = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&first, ALICE), BOB).await.unwrap();
    let valid = headers(&both, BOB);
    let mut missing = valid.clone();
    missing.remove(ACCOUNT);
    let mut duplicate = valid.clone();
    duplicate.append(ACCOUNT, HeaderValue::from_static(BOB));
    let mut foreign = valid.clone();
    foreign.insert(header::ORIGIN, HeaderValue::from_static("https://other.example.test"));
    let mut mixed = valid.clone();
    mixed.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer ignored"));
    let request = json!({"action":"request", "address":MAILBOX});
    for wrong in [
        missing,
        duplicate,
        foreign,
        mixed,
        headers(&both, ALICE),
        headers(&first, ALICE),
    ] {
        assert_eq!(
            submit(&server, wrong, request.clone()).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let forged = json!({"action":"request", "actor":ALICE, "address":MAILBOX});
    assert_eq!(
        submit(&server, valid.clone(), forged).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert!(sink.0.lock().unwrap().is_empty());
    let (a, b) = tokio::join!(
        submit(&server, valid.clone(), request.clone()),
        submit(&server, valid, request)
    );
    let mut outcomes = [a.status(), b.status()];
    outcomes.sort();
    assert_eq!(outcomes, [StatusCode::CONFLICT, StatusCode::SERVICE_UNAVAILABLE]);
    assert_eq!(sink.0.lock().unwrap().len(), 1);
}

/// If SMTP accepts a message but loses its reply, checking status cannot
/// send another code. A canceled code must not enroll either account.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn lost_delivery_reply_keeps_one_challenge_without_disclosing_the_contact() {
    let mut server = setup().await;
    let sink = Arc::new(LostAcknowledgment::default());
    let mail = Arc::clone(&sink);
    Arc::get_mut(&mut server).unwrap().mail = Some(mail);
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let pinned = headers(&alice, ALICE);
    let request = json!({"action":"request","address":MAILBOX});
    assert_eq!(
        submit(&server, pinned.clone(), request).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let status = json!({"action":"status"});
    let pending = response_body(submit(&server, pinned.clone(), status.clone()).await).await;
    assert_eq!(
        pending,
        json!({"actor":ALICE,"state":"pending","revision":pending["revision"],"hint":"p***@i***"})
    );
    let [code]: [String; 1] = sink.0.lock().unwrap().clone().try_into().unwrap();
    let bob = login(&server, &HeaderMap::new(), BOB).await.unwrap();
    let verify = json!({"action":"verify","revision":pending["revision"],"code":code});
    assert_eq!(
        submit(&server, headers(&bob, BOB), verify.clone()).await.status(),
        StatusCode::CONFLICT
    );
    let off = json!({"action":"remove","revision":pending["revision"]});
    assert_eq!(submit(&server, pinned.clone(), off).await.status(), StatusCode::OK);
    assert_eq!(
        submit(&server, pinned.clone(), verify).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        response_body(submit(&server, pinned, status).await).await,
        json!({"actor":ALICE,"state":"off"})
    );
    assert_eq!(sink.0.lock().unwrap().len(), 1);
}
