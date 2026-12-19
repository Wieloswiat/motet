//! An internal scene page; no HTTP method exposes it.

use std::fmt::{self, Write as _};
use std::io;
use std::time::{Duration, Instant};

use atproto_dasl::{DecodeConfig, from_slice_to_json_with_config};
use atproto_identity::resolve::{InputType, parse_input};
use atproto_record::tid::Tid;
use atproto_space::{RecordUri, SpaceUri};
use motet_lexicons::at_motet_pilot_memberscenecontinuation::DirectoryEntry;
use motet_lexicons::{Record, at_motet_pilot_scene::Scene};
use motet_rules::world::Place;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use sqlx::PgPool;

use super::reader::CheckedReader;
use super::{
    Client, MEMBERS_SCENE, MemberCredential, MemberScenes, ReaderError, ReaderRequest, RosterError, known_space,
};
use crate::archive::private::PrivateStore;
use crate::auth::scene_continuation::RestoredSelection;
use crate::auth::store::SessionRef;
use crate::private_spaces::access::PrivateResponse;
use crate::projection::private_scene::{self, BodyRef};
use crate::writes::world::members_scene::ValidatedOpened;

const STAGE_TIMEOUT: Duration = Duration::from_secs(10);
const PAGE_BYTES: usize = 1024 * 1024;
pub(in crate::private_spaces) const MAX_PLAY_SEQUENCE: u64 = (1_u64 << 53) - 1;
const SELECTION_LIFETIME: Duration = Duration::from_secs(120);

/// A short-lived scene choice verified by the server, not a reader grant or an OAuth continuation.
/// It is in-process only and cannot be serialized or replayed after a restart.
pub struct SceneSelection {
    session: SessionRef,
    space: SpaceUri,
    expected_generation: Option<Tid>,
    expires: Instant,
}

impl fmt::Debug for SceneSelection {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SceneSelection").finish_non_exhaustive()
    }
}

impl SceneSelection {
    pub(crate) fn from_open_receipt(receipt: &ValidatedOpened) -> Self {
        let (session, space, generation, selected) = receipt.selection_pin();
        Self {
            session,
            space: space.clone(),
            expected_generation: Some(generation),
            expires: selected + SELECTION_LIFETIME,
        }
    }

    pub(crate) fn from_continuation(restored: RestoredSelection) -> Self {
        let (session, space, expected_generation, expires) = restored.into_parts();
        Self {
            session,
            space,
            expected_generation,
            expires,
        }
    }

    pub(crate) const fn deadline(&self) -> Instant {
        self.expires
    }

    pub(crate) fn consent_target(&self) -> Option<(SessionRef, &SpaceUri, Option<Tid>)> {
        (Instant::now() < self.expires).then_some((self.session, &self.space, self.expected_generation))
    }
}

fn is_members_scene(space: &SpaceUri) -> bool {
    let scene = space.space_key.as_str();
    space.space_type.as_str() == MEMBERS_SCENE
        && matches!(parse_input(&space.space_did), Ok(InputType::Plc(did)) if did == space.space_did)
        && matches!(Tid::decode(scene), Ok(tid) if tid.encode() == scene)
}

pub(crate) enum SoleScene {
    Empty,
    Incomplete,
    Multiple(Vec<DirectoryEntry>),
    Selected(SceneSelection),
}

#[derive(Debug, thiserror::Error)]
pub enum SelectionError {
    #[error(transparent)]
    Directory(#[from] RosterError),
    #[error("the scene isn't available from the member directory")]
    Refused,
    #[error("the scene wasn't observed in the available member directory window")]
    Incomplete,
}

#[derive(Debug, thiserror::Error)]
pub enum SceneError {
    #[error(transparent)]
    Reader(#[from] ReaderError),
    #[error("private scene is unavailable")]
    Unavailable,
    #[error("private scene decision history exceeded the read budget")]
    DecisionBudget,
    #[error("private scene payload exceeded the read budget")]
    ByteBudget,
    #[error("private scene changed while staging the page")]
    Changed,
}

impl From<private_scene::Error> for SceneError {
    fn from(error: private_scene::Error) -> Self {
        match error {
            private_scene::Error::Budget => Self::DecisionBudget,
            private_scene::Error::Unavailable => Self::Unavailable,
        }
    }
}

/// The staged buffer is readable only through a consuming, fresh reader check.
pub struct StagedScene<'client, 'pds> {
    reader: ReaderRequest<'client, 'pds>,
    pool: PgPool,
    watermark: i64,
}

impl fmt::Debug for StagedScene<'_, '_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("StagedScene").finish_non_exhaustive()
    }
}

impl StagedScene<'_, '_> {
    /// A concurrent projection commit may include a closing or verified absence.
    /// The global watermark also rejects unrelated commits. A wired route
    /// should check only the relevant heads instead. A commit after this check
    /// can still race output, like a later revocation.
    pub async fn release(self, sponsor: &MemberCredential) -> Result<Vec<u8>, SceneError> {
        let current = tokio::time::timeout(STAGE_TIMEOUT, async {
            let mut conn = self.pool.acquire().await.map_err(|_| SceneError::Unavailable)?;
            private_scene::watermark(&mut conn).await.map_err(SceneError::from)
        })
        .await
        .map_err(|_| SceneError::Unavailable)??;
        if current != Some(self.watermark) {
            return Err(SceneError::Changed);
        }
        self.reader.release(sponsor).await.map_err(SceneError::Reader)
    }
}

impl<'pds> Client<'pds> {
    /// Accept only a positive verified roster hint from this reader's own session.
    /// The roster does not observe the scene's incarnation or authorize its contents.
    pub async fn select_member_scene(
        &self,
        session: &SessionRef,
        world: &str,
        scene: &str,
    ) -> Result<SceneSelection, SelectionError> {
        let space = known_space(world, &format!("at:space/{world}/{MEMBERS_SCENE}/{scene}"))
            .map_err(|_| SelectionError::Refused)?;
        if !is_members_scene(&space) {
            return Err(SelectionError::Refused);
        }
        let directory = self.member_scenes(session, world).await?;
        select_hint(*session, space, &directory)
    }

    /// Both listing and choosing use a fresh, complete roster for the current session.
    pub(crate) async fn select_directory_scene(
        &self,
        session: &SessionRef,
        world: &str,
        choice: Option<&str>,
    ) -> Result<SoleScene, RosterError> {
        self.member_scenes(session, world).await?.select(session, world, choice)
    }

    /// Stage already admitted material using only the selected reader's exact scene consent.
    pub async fn stage_selected_scene(
        &self,
        session: &SessionRef,
        pool: &PgPool,
        store: &PrivateStore,
        selection: &SceneSelection,
        after: Option<Place>,
    ) -> Result<StagedScene<'_, 'pds>, SceneError> {
        tokio::time::timeout(STAGE_TIMEOUT, async {
            let reader = self.begin_selected_reader(session, selection).await?;
            stage_page(reader, pool, store, after).await
        })
        .await
        .map_err(|_| SceneError::Unavailable)?
    }

    pub(super) async fn begin_selected_reader(
        &self,
        session: &SessionRef,
        selection: &SceneSelection,
    ) -> Result<CheckedReader<'_, 'pds>, ReaderError> {
        let (owner, space, expected_generation) = selection.consent_target().ok_or(ReaderError::Stale)?;
        if owner != *session {
            return Err(ReaderError::Session);
        }
        self.begin_scene_reader(session, space.clone(), expected_generation.map(|tid| tid.as_u64()))
            .await
    }

    pub(crate) async fn post_selection_generation(
        &self,
        session: &SessionRef,
        selection: &SceneSelection,
    ) -> Result<u64, ReaderError> {
        let reader = self.begin_selected_reader(session, selection).await?;
        Ok(reader.audience().generation)
    }

    /// Check the exact World record before sending a new author version.
    /// A later cast change can still race the PDS write; admission decides again.
    pub(crate) async fn check_post_author(
        &self,
        session: &SessionRef,
        space: &SpaceUri,
        generation: Option<u64>,
        author: &str,
    ) -> Result<u64, ReaderError> {
        let reader = self.begin_scene_reader(session, space.clone(), generation).await?;
        let world = reader.world_snapshot().await?;
        let record = world
            .records()
            .iter()
            .find(|record| record.collection == Scene::NSID && record.rkey == space.space_key.as_str())
            .ok_or(ReaderError::NotFound)?;
        let config = DecodeConfig::default().with_no_floats(true).with_int64_range_only(true);
        let value = from_slice_to_json_with_config(&record.value, config).map_err(|_| ReaderError::Unavailable)?;
        let scene: Scene = serde_json::from_value(value).map_err(|_| ReaderError::Unavailable)?;
        reader.recheck_world_snapshot(world.commit()).await?;
        if scene.state != "open" || !scene.cast.iter().any(|did| did == author) {
            return Err(ReaderError::NotFound);
        }
        Ok(reader.audience().generation)
    }

    pub(crate) async fn recheck_post_scene(
        &self,
        session: &SessionRef,
        space: &SpaceUri,
        generation: u64,
    ) -> Result<(), ReaderError> {
        self.begin_scene_reader(session, space.clone(), Some(generation))
            .await?;
        Ok(())
    }

    /// Read one members-scene page for the live session, then stage it for a
    /// fresh check before output. This does not expose a route or cache entry.
    pub async fn stage_admitted_scene(
        &self,
        session: &SessionRef,
        pool: &PgPool,
        store: &PrivateStore,
        world: &str,
        scene: &str,
        after: Option<Place>,
    ) -> Result<StagedScene<'_, 'pds>, SceneError> {
        tokio::time::timeout(STAGE_TIMEOUT, async {
            let space = known_space(world, &format!("at:space/{world}/{MEMBERS_SCENE}/{scene}"))
                .map_err(|_| ReaderError::NotFound)?;
            let reader = self.begin_reader(session, space).await?;
            stage_page(reader, pool, store, after).await
        })
        .await
        .map_err(|_| SceneError::Unavailable)?
    }
}

impl MemberScenes {
    pub(super) fn select(
        &self,
        session: &SessionRef,
        world: &str,
        choice: Option<&str>,
    ) -> Result<SoleScene, RosterError> {
        // Never reinterpret a stale selection as a request for the last remaining scene.
        let key = match (self.complete, self.scene_keys.as_slice(), choice) {
            (false, _, None) => return Ok(SoleScene::Incomplete),
            (true, [], None) => return Ok(SoleScene::Empty),
            (true, [key], None) => key.as_str(),
            (true, _, None) => {
                let choices = self
                    .unique_labels()
                    .map(|(label, key)| DirectoryEntry {
                        choice: directory_choice(session, world, key, label),
                        label: label.to_owned(),
                        extra: serde_json::Map::new(),
                    })
                    .collect();
                return Ok(SoleScene::Multiple(choices));
            }
            (true, [_, _, ..], Some(requested)) => self
                .unique_labels()
                .find_map(|(label, key)| (directory_choice(session, world, key, label) == requested).then_some(key))
                .ok_or(RosterError::Refused)?,
            (_, _, Some(_)) => return Err(RosterError::Refused),
        };
        let space =
            known_space(world, &format!("at:space/{world}/{MEMBERS_SCENE}/{key}")).map_err(|_| RosterError::Refused)?;
        if !is_members_scene(&space) {
            return Err(RosterError::Refused);
        }
        let selection = select_hint(*session, space, self).map_err(|_| RosterError::Refused)?;
        Ok(SoleScene::Selected(selection))
    }
}

// A choice identifies a displayed row, not a credential. Bind the browser session
// so a second account in the same tab cannot reuse the previous reader's list.
fn directory_choice(session: &SessionRef, world: &str, scene: &str, label: &str) -> String {
    let mut digest = Sha256::new_with_prefix(b"motet/member-scene-choice/v1\0");
    digest.update(session.as_bytes());
    digest.update(world);
    digest.update([0]);
    digest.update(scene);
    digest.update([0]);
    digest.update(label);
    let mut choice = String::with_capacity(64);
    for byte in digest.finalize() {
        write!(choice, "{byte:02x}").expect("writing to a string cannot fail");
    }
    choice
}

fn select_hint(
    session: SessionRef,
    space: SpaceUri,
    directory: &MemberScenes,
) -> Result<SceneSelection, SelectionError> {
    if !directory.scene_keys.iter().any(|key| key == space.space_key.as_str()) {
        return Err(if directory.complete {
            SelectionError::Refused
        } else {
            SelectionError::Incomplete
        });
    }
    Ok(SceneSelection {
        session,
        space,
        expected_generation: None,
        expires: Instant::now() + SELECTION_LIFETIME,
    })
}

async fn stage_page<'client, 'pds>(
    reader: CheckedReader<'client, 'pds>,
    pool: &PgPool,
    store: &PrivateStore,
    after: Option<Place>,
) -> Result<StagedScene<'client, 'pds>, SceneError> {
    let audience = reader.audience();
    let plan = private_scene::plan(pool, audience, after)
        .await?
        .ok_or(ReaderError::NotFound)?;
    let response = stage_parsed_page(reader, store, plan.scene, plan.places, plan.next, PageFormat::Pinned).await?;
    Ok(StagedScene {
        reader: response,
        pool: pool.clone(),
        watermark: plan.watermark,
    })
}

#[derive(Clone, Copy)]
pub(super) enum PageFormat {
    Pinned,
    Play,
}

pub(super) async fn stage_parsed_page<'client, 'pds>(
    reader: CheckedReader<'client, 'pds>,
    store: &PrivateStore,
    scene: BodyRef,
    body_refs: Vec<(Place, Option<BodyRef>)>,
    next: Option<Place>,
    format: PageFormat,
) -> Result<ReaderRequest<'client, 'pds>, SceneError> {
    let mut remaining = PAGE_BYTES;
    let scene = materialize(store, scene, &mut remaining).await?;
    let mut places = Vec::with_capacity(body_refs.len());
    for (place, body) in body_refs {
        let post = match body {
            Some(body) => Some(materialize(store, body, &mut remaining).await?),
            None => None,
        };
        places.push(PlacedPost { place, post });
    }
    let mut output = BoundedPage(Vec::new());
    let page = Page { scene, places, next };
    match format {
        PageFormat::Pinned => serde_json::to_writer(&mut output, &page),
        PageFormat::Play => serde_json::to_writer(&mut output, &PlayPage::from_page(page)?),
    }
    .map_err(|error| {
        if error.is_io() {
            SceneError::ByteBudget
        } else {
            SceneError::Unavailable
        }
    })?;
    let response = PrivateResponse::new(reader.audience().clone(), output.0);
    reader.stage(response).map_err(SceneError::Reader)
}

#[derive(Serialize)]
struct Page {
    scene: PinnedRecord,
    places: Vec<PlacedPost>,
    next: Option<Place>,
}

#[derive(Serialize)]
struct PlayPage {
    title: String,
    places: Vec<PlayPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Place>,
}

impl PlayPage {
    fn from_page(
        Page {
            mut scene,
            places,
            next,
        }: Page,
    ) -> Result<Self, SceneError> {
        let title = take_text(&mut scene.value, "title")?;
        let places = places
            .into_iter()
            .map(PlayPlace::from_placed)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            title,
            places,
            next: next.map(play_place).transpose()?,
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum PlayPlace {
    Post {
        place: Place,
        body: String,
        register: PlayRegister,
    },
    Withheld {
        place: Place,
    },
}

impl PlayPlace {
    fn from_placed(PlacedPost { place, post }: PlacedPost) -> Result<Self, SceneError> {
        let place = play_place(place)?;
        let Some(mut post) = post else {
            return Ok(Self::Withheld { place });
        };
        let body = take_text(&mut post.value, "body")?;
        let register = match post.value.get("register").and_then(Value::as_str) {
            Some("in-character") => PlayRegister::InCharacter,
            Some("out-of-character") => PlayRegister::OutOfCharacter,
            _ => return Err(SceneError::Unavailable),
        };
        Ok(Self::Post { place, body, register })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum PlayRegister {
    InCharacter,
    OutOfCharacter,
}

fn play_place(place: Place) -> Result<Place, SceneError> {
    if place.seq > MAX_PLAY_SEQUENCE {
        return Err(SceneError::Unavailable);
    }
    Ok(place)
}

fn take_text(value: &mut Value, field: &str) -> Result<String, SceneError> {
    match value.get_mut(field).map(Value::take) {
        Some(Value::String(text)) => Ok(text),
        _ => Err(SceneError::Unavailable),
    }
}

#[derive(Serialize)]
struct PlacedPost {
    place: Place,
    post: Option<PinnedRecord>,
}

#[derive(Serialize)]
struct PinnedRecord {
    uri: String,
    cid: String,
    value: Value,
}

async fn materialize(store: &PrivateStore, body: BodyRef, remaining: &mut usize) -> Result<PinnedRecord, SceneError> {
    let raw = store
        .read_payload(&body.scope, &body.pin, body.locator)
        .await
        .map_err(|_| SceneError::Unavailable)?;
    *remaining = remaining.checked_sub(raw.len()).ok_or(SceneError::ByteBudget)?;
    let config = DecodeConfig::default().with_no_floats(true).with_int64_range_only(true);
    let value = from_slice_to_json_with_config(&raw, config).map_err(|_| SceneError::Unavailable)?;
    let space = body
        .scope
        .space
        .space_ref()
        .parse()
        .map_err(|_| SceneError::Unavailable)?;
    let uri = RecordUri::new(
        space,
        body.scope.repo,
        body.pin.address.collection,
        body.pin.address.rkey,
    );
    Ok(PinnedRecord {
        uri: uri.to_string(),
        cid: body.pin.cid,
        value,
    })
}

struct BoundedPage(Vec<u8>);

impl io::Write for BoundedPage {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > PAGE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("private scene page exceeded limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Display only admitted text and numeric positions, never the source
    /// identifiers carried by the internal read. Equal content is not one place.
    #[test]
    fn play_presentation_keeps_distinct_places_but_not_private_identifiers() {
        let pinned = |value| PinnedRecord {
            cid: "private-cid".into(),
            uri: "private-uri".into(),
            value,
        };
        let post = || {
            pinned(
                serde_json::json!({"body":"same text","register":"out-of-character","scene":"hidden","author":"hidden"}),
            )
        };
        let place = |seq| Place { epoch: 2, seq };
        let page = PlayPage::from_page(Page {
            scene: pinned(serde_json::json!({"title":"A scene","openedBy":"hidden"})),
            places: vec![
                PlacedPost {
                    place: place(4),
                    post: Some(post()),
                },
                PlacedPost {
                    place: place(5),
                    post: Some(post()),
                },
                PlacedPost {
                    place: place(6),
                    post: None,
                },
            ],
            next: Some(place(MAX_PLAY_SEQUENCE)),
        })
        .expect("safe authorized presentation");
        let rendered = serde_json::to_value(page).expect("play wire JSON");
        assert!(
            rendered
                == serde_json::json!({"title":"A scene","places":[
            {"kind":"post","place":{"epoch":2,"seq":4},"body":"same text","register":"out-of-character"},
            {"kind":"post","place":{"epoch":2,"seq":5},"body":"same text","register":"out-of-character"},
            {"kind":"withheld","place":{"epoch":2,"seq":6}}
        ],"next":{"epoch":2,"seq":MAX_PLAY_SEQUENCE}}),
            "presentation leaked a field or lost a place"
        );
        assert!(
            PlayPage::from_page(Page {
                scene: pinned(serde_json::json!({"title":"A scene"})),
                places: vec![],
                next: Some(place(MAX_PLAY_SEQUENCE + 1)),
            })
            .is_err()
        );
    }

    /// An admitted body without a recognized register is not a valid preview or a withheld place.
    #[test]
    fn play_presentation_rejects_malformed_admitted_post() {
        let post = PinnedRecord {
            uri: "internal-uri".into(),
            cid: "internal-cid".into(),
            value: serde_json::json!({"body":"admitted source","register":"unexpected"}),
        };
        let placed = PlacedPost {
            place: Place { epoch: 0, seq: 1 },
            post: Some(post),
        };
        assert!(matches!(PlayPlace::from_placed(placed), Err(SceneError::Unavailable)));
    }

    /// A displayed choice must still name the same unique row. A positional
    /// choice or a fallback to the sole remaining scene could select a different consent target.
    #[test]
    fn directory_choice_cannot_follow_a_reassigned_label_or_changed_account() {
        let session = SessionRef::from_db(&[15; 32]).expect("fixture session");
        let other = SessionRef::from_db(&[16; 32]).expect("other session");
        let world = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
        let other_world = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
        let first = "3k5c5oqqa2222";
        let second = "3k5c5oqqa2223";
        let third = "3k5c5oqqa2224";
        let roster = |rows: &[(&str, Option<&str>)]| {
            MemberScenes::from_hints(
                rows.iter()
                    .map(|(key, label)| ((*key).to_owned(), label.map(str::to_owned))),
                true,
            )
        };
        let directory = roster(&[(first, None), (second, Some("Harbor"))]);
        let SoleScene::Multiple(choices) = directory.select(&session, world, None).expect("complete roster") else {
            panic!("a single labeled option must not auto-select among several scenes");
        };
        let [entry] = choices.as_slice() else {
            panic!("only the labeled scene should be offered")
        };
        let choice = Some(entry.choice.as_str());
        assert_eq!(entry.label, "Harbor");
        assert!(
            matches!(directory.select(&session, world, choice), Ok(SoleScene::Selected(selection))
            if matches!(selection.consent_target(), Some((bound, space, None))
                if bound == session && space.space_did == world && space.space_key.as_str() == second))
        );
        assert!(matches!(
            directory.select(&other, world, choice),
            Err(RosterError::Refused)
        ));
        assert!(matches!(
            directory.select(&session, other_world, choice),
            Err(RosterError::Refused)
        ));
        assert!(matches!(
            directory.select(&session, world, Some(second)),
            Err(RosterError::Refused)
        ));

        let duplicate = roster(&[(first, Some("Harbor")), (second, Some("Harbor")), (third, Some("Gate"))]);
        assert!(
            matches!(duplicate.select(&session, world, None), Ok(SoleScene::Multiple(rows))
            if matches!(rows.as_slice(), [row] if row.label == "Gate"))
        );
        let mut partial = directory;
        partial.complete = false;
        assert!(matches!(
            partial.select(&session, world, None),
            Ok(SoleScene::Incomplete)
        ));
        for changed in [
            partial,
            duplicate,
            roster(&[(first, None)]),
            roster(&[(first, Some("Harbor")), (second, None)]),
            roster(&[(first, None), (second, Some("Quay"))]),
        ] {
            assert!(matches!(
                changed.select(&session, world, choice),
                Err(RosterError::Refused)
            ));
        }
    }

    /// A bounded roster can omit a scene still in the unread suffix; a positive hint is usable either way.
    #[test]
    fn omitted_scene_is_not_a_complete_miss_in_a_partial_roster() {
        let session = SessionRef::from_db(&[15; 32]).expect("fixture session");
        let world = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
        let key = "3k5c5oqqa2222";
        let space = known_space(world, &format!("at:space/{world}/{MEMBERS_SCENE}/{key}")).expect("scene");
        let mut directory = MemberScenes::from_hints(std::iter::empty(), false);
        assert!(matches!(
            select_hint(session, space.clone(), &directory),
            Err(SelectionError::Incomplete)
        ));
        directory.complete = true;
        assert!(matches!(
            select_hint(session, space.clone(), &directory),
            Err(SelectionError::Refused)
        ));
        directory.complete = false;
        directory.scene_keys.push(key.into());
        let selection = select_hint(session, space, &directory).expect("verified positive hint");
        assert!(matches!(selection.consent_target(), Some((bound, _, None)) if bound == session));
    }
}
