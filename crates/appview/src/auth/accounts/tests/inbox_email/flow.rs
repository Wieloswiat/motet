use std::sync::OnceLock;

use object_store::memory::InMemory;

use super::*;
use crate::archive::Archive;

#[derive(Default)]
struct DeliveredCode(OnceLock<String>);

#[async_trait::async_trait]
impl Mailer for DeliveredCode {
    async fn verify(&self, address: &str, code: &str) -> Result<(), ()> {
        assert_eq!(address, MAILBOX);
        self.0.set(code.to_owned()).unwrap();
        Ok(())
    }

    async fn remind(&self, _: &str) -> Result<(), ()> {
        panic!("verifying an address must not send a reminder")
    }
}

/// A legacy preference must not enroll a player or undo an opt-out. Reusing the
/// pending revision would let a second tab cancel an already verified address.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn verified_daily_reminders_survive_reload_until_the_player_opts_out() {
    let mut server = setup().await;
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    crate::projection::ensure(&server.pool, &archive).await.unwrap();
    sqlx::query("INSERT INTO service.inbox_preferences(actor, email) VALUES ($1, 'daily')")
        .bind(ALICE)
        .execute(&server.pool)
        .await
        .unwrap();
    let sink = Arc::new(DeliveredCode::default());
    let mail = Arc::clone(&sink);
    Arc::get_mut(&mut server).unwrap().mail = Some(mail);
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let send = async |input| {
        let reply = submit(&server, headers(&alice, ALICE), input).await;
        assert_eq!(reply.status(), StatusCode::OK);
        response_body(reply).await
    };
    let status = || send(json!({"action":"status"}));
    let off = json!({"actor":ALICE,"state":"off"});
    assert_eq!(status().await, off);

    let pending = send(json!({"action":"request","address":MAILBOX})).await;
    assert_eq!(
        pending,
        json!({"actor":ALICE,"state":"pending","revision":pending["revision"],"hint":"p***@i***"})
    );
    let code = sink.0.get().unwrap();
    let daily = send(json!({"action":"verify","revision":pending["revision"],"code":code})).await;
    assert_eq!(
        daily,
        json!({"actor":ALICE,"state":"daily","revision":daily["revision"],"hint":"p***@i***"})
    );
    let stale = json!({"action":"remove","revision":pending["revision"]});
    assert_eq!(
        submit(&server, headers(&alice, ALICE), stale).await.status(),
        StatusCode::CONFLICT
    );
    let reloaded = status().await;
    assert_eq!(reloaded, daily);
    assert_eq!(
        send(json!({"action":"remove","revision":reloaded["revision"]})).await,
        off
    );
    assert_eq!(status().await, off);
}
