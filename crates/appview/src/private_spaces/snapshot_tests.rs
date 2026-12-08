use atproto_space::mac::parse_mac_request;
use atproto_space::set_hash::{LtHash, SetHash, record_element_bytes};
use atproto_space::sync::{SerializedRecord, serialize_repo};
use atproto_space::{CommitContext, SharedSecret, create_commit};
use motet_spaces::SpaceId;
use serde_json::json;

use super::*;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const PLAYER: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const SCENE: &str = "3k5c5oqqa2222";
const OTHER: &str = "3k5c5oqqa2223";
const POST: &str = "3k5c5oqqa2224";
const REV: &str = "3k5c5oqqa2225";
const KEY_SHARE: &str = "did:key:zDnaeSbd3s5PNNoJoBUfsEB1zTsEgkmamvMsSoRgUhpCo8gin";

fn audience() -> SpaceGeneration {
    SpaceGeneration {
        space: SpaceId {
            authority: WORLD.into(),
            kind: motet_lexicons::at_motet_pilot_space_membersscene::NSID.into(),
            key: SCENE.into(),
        },
        generation: 42,
    }
}

fn space() -> SpaceUri {
    audience().space.space_ref().parse().expect("fixture Space")
}

fn post(scene: &str, body: &str) -> Value {
    json!({"$type": Post::NSID, "world": WORLD, "scene": scene, "body": body,
           "register": "out-of-character", "createdAt": "2026-12-08T00:00:00Z"})
}

fn record(collection: &str, key: &str, value: &Value) -> SerializedRecord {
    SerializedRecord::encode(collection, key, value).expect("encode fixture record")
}

fn archive(space: &SpaceUri, repo: &str, rev: &str, records: Vec<SerializedRecord>) -> (Vec<u8>, VerifyRepoParams) {
    let mut fold = LtHash::empty();
    for record in &records {
        fold.add(&record_element_bytes(
            &record.collection,
            &record.rkey,
            &record.cid.to_string(),
        ));
    }
    let commit = create_commit(
        &fold,
        &CommitContext {
            repo: repo.into(),
            space: space.to_string(),
            rev: rev.into(),
        },
    );
    let header = format_mac_request(MacProfile::Commit, KEY_SHARE).expect("fixture key share");
    let request = parse_mac_request(Some(&header), MacProfile::Commit)
        .expect("parse fixture MAC request")
        .expect("fixture commit MAC");
    let secret = SharedSecret::from_bytes([17; 32]);
    let mac = commit.mac_headers(&request, &secret).expect("fixture commit MAC");
    let params = VerifyRepoParams::new(space.to_string(), repo, KEY_SHARE, secret, mac.into());
    (serialize_repo(&commit, records).expect("fixture STAR bytes"), params)
}

async fn check(
    bytes: &[u8],
    params: &VerifyRepoParams,
    count: usize,
    storage: usize,
) -> Result<VerifiedSceneRepo, Error> {
    let repo = verify_repo_star(bytes, params).await.map_err(|_| Error::Archive)?;
    collect(repo, &space(), &audience(), count, storage).await
}

/// Exercise the complete parser and verifier before an archive test gets a value.
pub(crate) async fn verified_fixture(
    expected: &SpaceGeneration,
    repo: &str,
    rev: &str,
    records: Vec<SerializedRecord>,
) -> VerifiedSceneRepo {
    let space = expected.space.space_ref().parse().expect("fixture Space URI");
    let (bytes, params) = archive(&space, repo, rev, records);
    let verified = verify_repo_star(bytes.as_slice(), &params)
        .await
        .expect("signed fixture STAR");
    collect(verified, &space, expected, MAX_RECORDS, MAX_STORED_BYTES)
        .await
        .expect("complete verified fixture")
}

/// Even an authentic commit and a valid first post are not a complete repo.
#[tokio::test]
async fn only_complete_digest_checked_streams_become_snapshots() {
    let record = record(Post::NSID, POST, &post(SCENE, "First private paragraph"));
    let expected_cid = record.cid;
    let verified = super::verified_fixture(&audience(), PLAYER, REV, vec![record.clone()]).await;
    let (archive, mut params) = archive(&space(), PLAYER, REV, vec![record]);
    assert_eq!(verified.expected_audience(), &audience());
    assert_eq!(verified.commit().repo, PLAYER);
    assert_eq!(verified.commit().rev, REV);
    assert_eq!(
        verified.records().first().expect("one complete record").cid,
        expected_cid
    );

    let mut tampered = archive.clone();
    let body = b"First private paragraph";
    let offset = tampered
        .windows(body.len())
        .position(|candidate| candidate == body)
        .expect("fixture record bytes");
    *tampered.get_mut(offset).expect("record byte") = b'W';
    let mut trailing = archive.clone();
    trailing.push(0);
    for bad in [
        tampered.as_slice(),
        archive.get(..archive.len() - 1).expect("trim STAR end marker"),
        trailing.as_slice(),
    ] {
        assert!(matches!(
            check(bad, &params, MAX_RECORDS, MAX_STORED_BYTES).await,
            Err(Error::Archive)
        ));
    }
    let mut wrong_author = params.clone();
    wrong_author.repo = WORLD.into();
    assert!(matches!(
        check(&archive, &wrong_author, MAX_RECORDS, MAX_STORED_BYTES).await,
        Err(Error::Archive)
    ));
    params.response.signature = None;
    assert!(matches!(
        check(&archive, &params, MAX_RECORDS, MAX_STORED_BYTES).await,
        Err(Error::Archive)
    ));
}

/// A different author's authentic bytes or valid private ref cannot alias
/// this audience; schema/role errors also prevent returning valid prefixes.
#[tokio::test]
async fn authenticated_bytes_still_need_a_matching_record_role_schema_and_audience() {
    let valid_post = post(SCENE, "First private paragraph");
    let mut wrong_ref = valid_post.clone();
    let cid = atproto_dasl::compute_cid_from_json(&valid_post).expect("fixture CID");
    let other = format!(
        "at:space/{WORLD}/{}/{OTHER}/{PLAYER}/{}/{POST}",
        space().space_type.as_str(),
        Post::NSID
    );
    wrong_ref["reply"] = json!({"uri": other, "cid": cid.to_string()});
    let mut invalid = post(SCENE, "Invalid record");
    invalid.as_object_mut().expect("fixture record map").remove("createdAt");
    for (world_or_player, rec, is_audience) in [
        (WORLD, record(Post::NSID, POST, &valid_post), false),
        (PLAYER, record(Post::NSID, POST, &invalid), false),
        (
            PLAYER,
            record(
                "at.motet.pilot.unknown",
                POST,
                &json!({"$type":"at.motet.pilot.unknown"}),
            ),
            false,
        ),
        (PLAYER, record(Post::NSID, POST, &post(OTHER, "Other scene")), true),
        (PLAYER, record(Post::NSID, POST, &wrong_ref), true),
    ] {
        let (bytes, params) = archive(&space(), world_or_player, REV, vec![rec]);
        let error = check(&bytes, &params, MAX_RECORDS, MAX_STORED_BYTES)
            .await
            .expect_err("not a trusted snapshot");
        assert_eq!(matches!(error, Error::Audience), is_audience);
    }
}

/// Neither many small records nor one large record can evade collector limits.
#[tokio::test]
async fn complete_archive_over_either_retained_budget_is_refused() {
    let records = [POST, REV]
        .into_iter()
        .map(|key| record(Post::NSID, key, &post(SCENE, "A private record")))
        .collect();
    let (bytes, params) = archive(&space(), PLAYER, REV, records);
    for (count, storage) in [(1, MAX_STORED_BYTES), (MAX_RECORDS, 128)] {
        assert!(matches!(
            check(&bytes, &params, count, storage).await,
            Err(Error::Limit)
        ));
    }
    assert_eq!(
        check(&bytes, &params, 2, MAX_STORED_BYTES)
            .await
            .expect("bounds met")
            .records()
            .len(),
        2
    );
}

/// The terminator at the transport budget must not hide an oversized later chunk.
#[tokio::test]
async fn byte_budget_cannot_turn_trailing_bytes_into_a_valid_end_of_stream() {
    let entry = record(Post::NSID, POST, &post(SCENE, "The whole record"));
    let (archive, params) = archive(&space(), PLAYER, REV, vec![entry]);
    let wire_limit = u64::try_from(archive.len()).expect("small fixture archive");
    let full = bytes::Bytes::from(archive);
    for inject_trailing in [false, true] {
        let mut chunks = vec![Ok::<_, io::Error>(full.clone())];
        if inject_trailing {
            chunks.push(Ok(bytes::Bytes::from_static(&[0])));
        }
        let mut over_budget = false;
        let stream = bounded_chunks(futures::stream::iter(chunks), wire_limit, &mut over_budget);
        let result = verify_and_collect(StreamReader::new(stream), &params, &space(), &audience()).await;
        assert_eq!(over_budget, inject_trailing);
        assert_eq!(result.is_err(), inject_trailing);
    }
}
