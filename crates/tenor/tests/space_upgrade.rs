//! An upgraded shard keeps old Space repositories addressable without changing their records.

use std::sync::Arc;

use atproto_space::SpaceUri;
use bytes::Bytes;
use motet_log::Log;
use motet_rules::Did;
use motet_tenor::keys::MasterKey;
use motet_tenor::publication::{Destination, Receipt};
use motet_tenor::shard::{Entry, FORMAT, Mutation, Shard, Write};
use motet_tenor::spaces;
use motet_tenor::store::keys;
use object_store::ObjectStore;
use object_store::memory::InMemory;
use serde_json::json;

const WORLD: &str = "did:plc:world";
const OLD: &str = "at://did:plc:world/space/group.opensocial.meta/self";
const NEW: &str = "at:space/did:plc:world/group.opensocial.meta/self";

fn set(key: impl Into<Bytes>, value: impl Into<Bytes>) -> Mutation {
    Mutation {
        key: key.into(),
        value: Some(value.into()),
    }
}

/// The startup migration must run after replay and only once. Otherwise a
/// legacy inventory row would become unreadable, or the writer set would vanish.
#[tokio::test]
async fn replayed_alpha_space_state_is_found_by_the_new_uri() {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let log = Log::new(Arc::clone(&store), "space-upgrade");
    let world = Did::new(WORLD);
    let space = SpaceUri::parse(NEW).expect("new URI");
    let old_writer_key = format!("s/notify/writer/{OLD}\0{WORLD}");
    let old_credential_key = keys::space_credential(OLD, &world, "old-token");
    let record_key = keys::space_record(&world, &space, "group.opensocial.space", "self");
    let record = Bytes::from(format!("{{\"space\":\"{OLD}\"}}"));
    let writer = Bytes::from_static(b"writer state");
    let receipt_key = keys::publication(4);
    let record_path = format!("/{WORLD}/at.motet.pilot.admission/receipt");
    let effects = Entry::Write(Write {
        mutations: vec![
            set(
                keys::space_info(&space),
                json!({
                    "space": OLD, "generation": "original", "deleted": false,
                    "indexed": true, "allowed_clients": null
                })
                .to_string(),
            ),
            set(old_writer_key.clone(), writer.clone()),
            set(old_credential_key.clone(), "retired"),
            set(record_key.clone(), record.clone()),
            set(
                receipt_key.clone(),
                json!({
                    "rkey": "receipt", "record": {"uri": format!("{OLD}{record_path}"), "cid": "retained-cid"},
                    "destination": {"Space": {"uri": OLD, "generation": "original"}},
                })
                .to_string(),
            ),
        ],
        events: Vec::new(),
    });
    log.writer()
        .await
        .expect("writer")
        .append(Bytes::from(json!({"format": FORMAT, "entries": [effects]}).to_string()))
        .await
        .expect("write old state only to the log");

    let master = Arc::new(MasterKey::from_bytes(&[5; 32]));
    let shard = Shard::open(Arc::clone(&store), "space-upgrade", Arc::clone(&master))
        .await
        .expect("migrate");
    let reader = shard.reader();
    let info = spaces::info(&reader, &space).await.expect("read migrated inventory");
    assert_eq!(info.generation, "original");
    assert_eq!(info.space.to_string(), NEW);
    assert_eq!(
        reader
            .get(&keys::space_notify_writer(&space, WORLD))
            .await
            .expect("read writer index"),
        Some(writer)
    );
    assert_eq!(
        reader
            .get(old_writer_key.as_bytes())
            .await
            .expect("read old writer index"),
        None
    );
    assert_eq!(
        reader.get(&old_credential_key).await.expect("read retired credentials"),
        None
    );
    assert_eq!(
        reader.get(&record_key).await.expect("read untouched record"),
        Some(record)
    );
    let receipt = reader
        .get(&receipt_key)
        .await
        .expect("read receipt")
        .expect("migrated receipt");
    let receipt: Receipt = serde_json::from_slice(&receipt).expect("decode receipt");
    assert_eq!(receipt.record.uri, format!("{NEW}{record_path}"));
    assert_eq!(receipt.record.cid, "retained-cid");
    assert!(
        matches!(receipt.destination, Destination::Space { uri, generation } if uri == space && generation == "original")
    );
    shard.close().await.expect("close upgraded shard");

    let segments = log.read_from(0).await.expect("read migrated log").len();
    let reopened = Shard::open(store, "space-upgrade", master).await.expect("reopen");
    assert_eq!(
        spaces::info(&reopened.reader(), &space)
            .await
            .expect("read after second open")
            .space,
        space
    );
    assert_eq!(
        log.read_from(0).await.expect("read log after second open").len(),
        segments
    );
}
