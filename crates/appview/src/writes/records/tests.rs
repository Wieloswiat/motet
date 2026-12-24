use serde_json::json;

use super::*;

const AUTHOR: &str = "did:plc:abcdefghijklmnopqrstuvwx";
const KEY: &str = "3jzfcijpj2z2a";

fn published(uri: &str, value: &Value) -> Value {
    let cid = compute_cid_from_json(value).expect("encodable fixture record");
    json!({"uri": uri, "cid": cid.to_string(), "value": value, "hostNote": "not part of the record"})
}

/// Rebuilding the record from editor fields would lose a future sheet field.
/// Copying the whole host reply instead would include unrelated metadata.
#[test]
fn export_preserves_only_the_complete_content_addressed_value() {
    let uri = format!("at://{AUTHOR}/{}/{KEY}", Character::NSID);
    let value = json!({"$type":Character::NSID, "name":"Tern", "createdAt":"2026-01-01T00:00:00Z",
        "sheet":{"homePort":"Old Harbour"}, "future":[1,2,3]});
    let card = published(&uri, &value);
    let reply = json!({"records":[card], "cursor":"next", "hostNote":"not an export"});
    let page = checked_page(reply, AUTHOR, Character::NSID, None).expect("verified page");
    assert_eq!(
        json!(page),
        json!({"records":[{"uri": uri, "cid": card["cid"], "value": value}], "cursor":"next"})
    );
}

/// A substituted path, type or extension must invalidate the entire page, even
/// when the advertised CID is well formed or the rest of the page checks out.
#[test]
fn a_foreign_or_unverifiable_record_never_enters_a_review() {
    let kind = Profile::NSID;
    let uri = format!("at://{AUTHOR}/{kind}/self");
    let value = json!({"$type":kind, "createdAt":"2026-01-01T00:00:00Z", "palette":"blue"});
    let original = published(&uri, &value);
    let mut changed = original.clone();
    changed["value"]["palette"] = json!("green");
    let mut invalid_cid = original.clone();
    invalid_cid["cid"] = json!("not-a-cid");
    let read = |record| checked_page(json!({"records":[record]}), AUTHOR, kind, None);
    assert!(read(original.clone()).is_ok());
    let selected = serde_json::from_value(json!({"uri":uri,"cid":original["cid"]})).unwrap();
    for wrong in [
        published(&format!("at://did:web:elsewhere.example/{kind}/self"), &value),
        published(&format!("at://{AUTHOR}/{kind}/{KEY}"), &value),
        published(&format!("at://{AUTHOR}/at.motet.pilot.scene/{KEY}"), &value),
        published(&uri, &json!({"$type":Post::NSID})),
        changed,
        invalid_cid,
    ] {
        assert_eq!(read(wrong.clone()), Err(upstream()));
        assert_eq!(check_current(wrong, AUTHOR, kind, &selected), Err(upstream()));
    }
}

/// A repeated cursor can trap an exporter in a loop; a duplicate URI can
/// offer two different versions of the same record for removal.
#[test]
fn review_rejects_stalled_pages_and_duplicate_addresses() {
    let kind = Post::NSID;
    let uri = format!("at://{AUTHOR}/{kind}/{KEY}");
    let one = published(&uri, &json!({"$type":kind, "body":"first"}));
    let two = published(&uri, &json!({"$type":kind, "body":"edited"}));
    for reply in [
        json!({"records":[one,two]}),
        json!({"records":[one], "cursor":"here"}),
        json!({"records":[one], "cursor":"x".repeat(513)}),
        json!({"records":[one], "cursor":"invalid\n"}),
    ] {
        assert_eq!(checked_page(reply, AUTHOR, kind, Some("here")), Err(upstream()));
    }
}
