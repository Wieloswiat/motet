//! Materialize private scene records and limit the play response to authorized display fields.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::io;
use std::time::{Duration, Instant};

use atproto_dasl::{DecodeConfig, from_slice_to_json_with_config};
use atproto_identity::resolve::{InputType, parse_input};
use atproto_lexicon::validation::{ValidateFlags, syntax::validate_datetime};
use atproto_record::tid::Tid;
use atproto_space::{RecordUri, SpaceUri, commit::Commit};
use motet_lexicons::at_motet_pilot_dicedefs::Result as Roll;
use motet_lexicons::at_motet_pilot_memberscenecontinuation::DirectoryEntry;
use motet_lexicons::at_motet_pilot_worlddefs::MemberRole;
use motet_lexicons::{
    Record, at_motet_pilot_scene::Scene, valid_member_character, valid_member_history, valid_member_roles,
};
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
use crate::auth::scene_continuation::{RestoredSelection, SceneUse};
use crate::auth::store::SessionRef;
use crate::private_spaces::access::PrivateResponse;
use crate::projection::private_scene::{self, BodyRef, Proof};
use crate::writes::world::member_activity::ActivityChoice;
use crate::writes::world::members_scene::ValidatedOpened;

const STAGE_TIMEOUT: Duration = Duration::from_secs(10);
const PAGE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_PLAY_SEQUENCE: u64 = (1_u64 << 53) - 1;
// Writing a forum post can take an evening. The choice names a scene; it
// never substitutes for the live membership and grant checks on each use.
const SELECTION_LIFETIME: Duration = Duration::from_hours(2);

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

    pub(crate) fn from_activity(choice: ActivityChoice) -> Self {
        let (session, space, generation) = choice.into_parts();
        Self {
            session,
            space,
            expected_generation: Some(generation),
            expires: Instant::now() + SELECTION_LIFETIME,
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

/// Journal writes can outlast the cast, the reader's grant or the World policy.
pub(crate) struct PostAuthorCheck<'client, 'pds> {
    reader: CheckedReader<'client, 'pds>,
    head: Commit,
}

impl PostAuthorCheck<'_, '_> {
    pub(crate) async fn recheck(self) -> Result<(), ReaderError> {
        self.reader.recheck_world_snapshot(&self.head).await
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

    pub(crate) async fn begin_selected_reader(
        &self,
        session: &SessionRef,
        selection: &SceneSelection,
    ) -> Result<CheckedReader<'_, 'pds>, ReaderError> {
        self.begin_selection(session, selection, SceneUse::Read).await
    }

    pub(super) async fn begin_selection(
        &self,
        session: &SessionRef,
        selection: &SceneSelection,
        usage: SceneUse,
    ) -> Result<CheckedReader<'_, 'pds>, ReaderError> {
        let (owner, space, expected_generation) = selection.consent_target().ok_or(ReaderError::Stale)?;
        if owner != *session {
            return Err(ReaderError::Session);
        }
        self.begin_scene_reader(
            session,
            space.clone(),
            expected_generation.map(|tid| tid.as_u64()),
            usage,
        )
        .await
    }

    pub(crate) async fn post_selection_generation(
        &self,
        session: &SessionRef,
        selection: &SceneSelection,
    ) -> Result<u64, ReaderError> {
        let reader = self.begin_selection(session, selection, SceneUse::Publish).await?;
        Ok(reader.audience().generation)
    }

    /// Check the exact World record before sending a new author version.
    /// A cast change or archive can still race the PDS write; admission decides again.
    pub(crate) async fn check_post_author(
        &self,
        session: &SessionRef,
        space: &SpaceUri,
        generation: u64,
        author: &str,
        post: &Value,
    ) -> Result<PostAuthorCheck<'_, 'pds>, ReaderError> {
        let reader = self
            .begin_scene_reader(session, space.clone(), Some(generation), SceneUse::Publish)
            .await?;
        let world = reader.world_snapshot().await?;
        let record = world
            .records()
            .iter()
            .find(|record| record.collection == Scene::NSID && record.rkey == space.space_key.as_str())
            .ok_or(ReaderError::NotFound)?;
        let config = DecodeConfig::default().with_no_floats(true).with_int64_range_only(true);
        let value = from_slice_to_json_with_config(&record.value, config).map_err(|_| ReaderError::Unavailable)?;
        let scene = parse_scene(value).ok_or(ReaderError::Unavailable)?;
        reader.recheck_world_snapshot(world.commit()).await?;
        // The sender also checks the assignment at the tenor before dispatch.
        let speaker = if post.get("npc").is_some() {
            crate::api::npc_grant(post, author, true).is_some()
        } else {
            valid_speaker(post, author, scene.member_roles.as_deref().unwrap_or_default())
        };
        if scene.state != "open" || !scene.cast.iter().any(|did| did == author) || !speaker {
            return Err(ReaderError::NotFound);
        }
        Ok(PostAuthorCheck {
            reader,
            head: world.commit().clone(),
        })
    }

    pub(crate) async fn recheck_post_scene(
        &self,
        session: &SessionRef,
        space: &SpaceUri,
        generation: u64,
    ) -> Result<(), ReaderError> {
        // An archive must not block read-back or a lost admission receipt.
        self.begin_scene_reader(session, space.clone(), Some(generation), SceneUse::Read)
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

pub(in crate::private_spaces) fn select_hint(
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

pub(super) enum PageFormat {
    Pinned,
    Play(BTreeMap<Place, Proof>),
}

pub(super) async fn stage_parsed_page<'client, 'pds>(
    reader: CheckedReader<'client, 'pds>,
    store: &PrivateStore,
    scene: BodyRef,
    body_refs: Vec<(Place, Option<BodyRef>)>,
    next: Option<Place>,
    format: PageFormat,
) -> Result<ReaderRequest<'client, 'pds>, SceneError> {
    let output = page_bytes(store, scene, body_refs, next, format, reader.archived()).await?;
    let response = PrivateResponse::new(reader.audience().clone(), output);
    reader.stage(response).map_err(SceneError::Reader)
}

async fn page_bytes(
    store: &PrivateStore,
    scene: BodyRef,
    body_refs: Vec<(Place, Option<BodyRef>)>,
    mut next: Option<Place>,
    format: PageFormat,
    archived: bool,
) -> Result<Vec<u8>, SceneError> {
    let mut remaining = PAGE_BYTES;
    let scene = materialize(store, scene, &mut remaining).await?;
    let mut places: Vec<PlacedPost> = Vec::with_capacity(body_refs.len());
    for (place, body) in body_refs {
        let post = match body {
            Some(body) => match materialize(store, body, &mut remaining).await {
                Err(SceneError::ByteBudget) => {
                    next = Some(places.last().ok_or(SceneError::ByteBudget)?.place);
                    break;
                }
                result => Some(result?),
            },
            None => None,
        };
        places.push(PlacedPost { place, post });
    }
    let mut page = Page { scene, places, next };
    match format {
        PageFormat::Pinned => encode_page(&mut page, |page| {
            page.next = Some(shorten(&mut page.places)?.place);
            Ok(())
        }),
        PageFormat::Play(proofs) => {
            let mut play = PlayPage::from_page(page, proofs, archived)?;
            encode_page(&mut play, PlayPage::shorten)
        }
    }
}

#[derive(Serialize)]
struct Page {
    scene: PinnedRecord,
    places: Vec<PlacedPost>,
    next: Option<Place>,
}

fn parse_scene(value: Value) -> Option<Scene> {
    if ["memberRoles", "memberHistory", "editRevision"]
        .iter()
        .any(|field| value.get(*field).is_some_and(Value::is_null))
    {
        return None;
    }
    let scene: Scene = serde_json::from_value(value).ok()?;
    let roles = scene.member_roles.as_deref().unwrap_or_default();
    let history_valid = match (&scene.edit_revision, &scene.member_history) {
        (None, None) => true,
        (Some(revision), Some(history)) => {
            Tid::decode(revision).is_ok_and(|tid| tid.encode() == *revision) && valid_member_history(roles, history)
        }
        _ => false,
    };
    (scene.characters.is_none() && history_valid && valid_member_roles(roles, &scene.cast)).then_some(scene)
}

fn valid_speaker(post: &Value, author: &str, roles: &[MemberRole]) -> bool {
    let Some(register) = post.get("register").and_then(Value::as_str) else {
        return false;
    };
    let character = match post.get("memberCharacter") {
        None => None,
        Some(Value::String(id)) => Some(id.as_str()),
        _ => return false,
    };
    // Legacy posts could link a public card. Never resolve it or mix it with private roles.
    (roles.is_empty() || post.get("character").is_none()) && valid_member_character(author, register, character, roles)
}

// An admitted narrator may have received a role later. The pinned author
// still has to match any role named in the post.
fn valid_byline(post: &Value, author: &str, roles: &[MemberRole], history: Option<&[MemberRole]>) -> bool {
    match history {
        None => valid_speaker(post, author, roles),
        Some(_) if post.get("memberCharacter").is_none() => valid_speaker(post, author, &[]),
        Some(former) => valid_speaker(post, author, roles) || valid_speaker(post, author, former),
    }
}

#[derive(Serialize)]
struct PlayPage {
    title: String,
    #[serde(rename = "memberRoles", skip_serializing_if = "Option::is_none")]
    member_roles: Option<Vec<MemberRole>>,
    #[serde(rename = "memberHistory", skip_serializing_if = "Option::is_none")]
    member_history: Option<Vec<MemberRole>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    closed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    archived: bool,
    places: Vec<PlayPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Place>,
}

impl PlayPage {
    fn from_page(
        Page { scene, places, next }: Page,
        mut proofs: BTreeMap<Place, Proof>,
        archived: bool,
    ) -> Result<Self, SceneError> {
        let scene = parse_scene(scene.value).ok_or(SceneError::Unavailable)?;
        let assignments = scene.member_roles.as_deref().unwrap_or_default();
        let places = places
            .into_iter()
            .map(|post| {
                let proof = proofs.remove(&post.place).unwrap_or_default();
                PlayPlace::from_placed(post, proof, assignments, scene.member_history.as_deref())
            })
            .collect::<Result<_, _>>()?;
        let mut page = Self {
            title: scene.title,
            member_roles: scene.member_roles,
            member_history: scene.member_history,
            closed: scene.state == "closed",
            archived,
            places,
            next: next.map(play_place).transpose()?,
        };
        page.retain_bylines();
        Ok(page)
    }

    fn shorten(&mut self) -> Result<(), SceneError> {
        let (PlayPlace::Post { place, .. } | PlayPlace::Withheld { place }) = shorten(&mut self.places)?;
        self.next = Some(*place);
        self.retain_bylines();
        Ok(())
    }

    // Neither a withheld post nor a post cut to fit the byte limit should
    // disclose a former speaker. An empty list still marks an edited scene.
    fn retain_bylines(&mut self) {
        if let Some(history) = &mut self.member_history {
            history.retain(|role| {
                self.places
                    .iter()
                    .any(|entry| matches!(entry, PlayPlace::Post { member_character: Some(id), .. } if id == &role.id))
            });
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum PlayPlace {
    Post {
        place: Place,
        body: String,
        register: String,
        author: String,
        #[serde(rename = "memberCharacter", skip_serializing_if = "Option::is_none")]
        member_character: Option<String>,
        #[serde(rename = "npcName", skip_serializing_if = "Option::is_none")]
        npc_name: Option<String>,
        #[serde(rename = "npcAuthor", skip_serializing_if = "Option::is_none")]
        npc_author: Option<String>,
        #[serde(rename = "answeredRoll", skip_serializing_if = "std::ops::Not::not")]
        answered_roll: bool,
        #[serde(rename = "createdAt", skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        roll: Option<Box<Roll>>,
    },
    Withheld {
        place: Place,
    },
}

impl PlayPlace {
    fn from_placed(
        PlacedPost { place, post }: PlacedPost,
        proof: Proof,
        roles: &[MemberRole],
        history: Option<&[MemberRole]>,
    ) -> Result<Self, SceneError> {
        let place = play_place(place)?;
        let Some(mut post) = post else {
            return Ok(Self::Withheld { place });
        };
        // The archive pin fixes the author's repository. The record can claim any author.
        let author = post.uri.author_did;
        let unlabelled = post.value.get("labels").is_none();
        let npc = proof.npc_grant.and_then(|id| {
            let grant = crate::api::npc_grant(&post.value, &author, true)?;
            (unlabelled && grant.grant == id).then_some((grant.name, grant.author))
        });
        if npc.is_none() && !valid_byline(&post.value, &author, roles, history) {
            return Err(SceneError::Unavailable);
        }
        let (npc_name, npc_author) = npc.unzip();
        let roll = proof
            .roll
            .and_then(|result| crate::api::admitted_roll(&post.value, result));
        let answered_roll =
            unlabelled && crate::api::answered_roll(&post.value, proof.roll_prompt.as_deref(), roll.as_ref());
        let body = take_text(&mut post.value, "body")?;
        let register = take_text(&mut post.value, "register")?;
        let member_character = post
            .value
            .get("memberCharacter")
            .is_some()
            .then(|| take_text(&mut post.value, "memberCharacter"))
            .transpose()?;
        let created_at = match post.value.get_mut("createdAt").map(Value::take) {
            None => None,
            Some(Value::String(stamp)) if validate_datetime(&stamp, ValidateFlags::empty()).is_ok() => Some(stamp),
            _ => return Err(SceneError::Unavailable),
        };
        Ok(Self::Post {
            place,
            body,
            register,
            author,
            member_character,
            npc_name,
            npc_author,
            answered_roll,
            created_at,
            roll: roll.map(Box::new),
        })
    }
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
    #[serde(serialize_with = "serialize_uri")]
    uri: RecordUri,
    cid: String,
    value: Value,
}

fn serialize_uri<S: serde::Serializer>(uri: &RecordUri, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(uri)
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
        uri,
        cid: body.pin.cid,
        value,
    })
}

// JSON escaping can exceed the wire budget even when all raw records fit.
// Halving a 16-place page needs at most four cuts and never reads a body twice.
fn shorten<T>(places: &mut Vec<T>) -> Result<&T, SceneError> {
    places.truncate(places.len() / 2);
    places.last().ok_or(SceneError::ByteBudget)
}

fn encode_page<T: Serialize>(
    page: &mut T,
    cut: impl Fn(&mut T) -> Result<(), SceneError>,
) -> Result<Vec<u8>, SceneError> {
    let mut output = BoundedPage(Vec::new());
    loop {
        match serde_json::to_writer(&mut output, &*page) {
            Ok(()) => return Ok(output.0),
            Err(error) if error.is_io() => {
                cut(page)?;
                output.0.clear();
            }
            Err(_) => return Err(SceneError::Unavailable),
        }
    }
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
    use serde_json::json;

    use super::*;

    const AUTHOR: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    const WRITTEN: &str = "2026-12-24T01:00:00.123456Z";

    /// Sixteen legal bodies can exceed both the raw archive and escaped JSON
    /// limits. A shortened page must not skip the first post that did not fit.
    #[tokio::test]
    #[ignore = "integration: PostgreSQL"]
    async fn oversized_private_pages_resume_at_the_first_unread_place() {
        use super::super::reader_tests::{fixture_audience, long_scene};

        let pool = motet_testkit::services::database().await;
        let audience = fixture_audience();
        let store = long_scene(&pool, &audience).await;
        let mut after = None;
        let mut expected = 1;
        loop {
            let plan = private_scene::plan(&pool, &audience, after).await.unwrap().unwrap();
            let bytes = page_bytes(
                &store,
                plan.scene,
                plan.places,
                plan.next,
                PageFormat::Play(BTreeMap::new()),
                false,
            )
            .await
            .unwrap();
            assert!(bytes.len() <= PAGE_BYTES);
            let page: Value = serde_json::from_slice(&bytes).unwrap();
            let places = page["places"].as_array().unwrap();
            assert_ne!(places.as_slice(), [] as [Value; 0]);
            for entry in places {
                assert_eq!(entry["place"]["seq"], expected);
                assert_eq!(entry["body"].as_str().unwrap().len(), 65_536);
                expected += 1;
            }
            let Some(next) = page.get("next") else { break };
            assert_eq!(next, &places.last().unwrap()["place"]);
            after = Some(serde_json::from_value(next.clone()).unwrap());
        }
        assert_eq!(expected, 17);
    }

    fn pinned(value: Value) -> PinnedRecord {
        let uri = format!(
            "at:space/did:plc:bbbbbbbbbbbbbbbbbbbbbbbb/{MEMBERS_SCENE}/3k5c5oqqa2222/{AUTHOR}/at.motet.pilot.post/3k5c5oqqa2223"
        );
        PinnedRecord {
            cid: "private-cid".into(),
            uri: RecordUri::parse(&uri).expect("private test URI"),
            value,
        }
    }

    fn pinned_scene() -> PinnedRecord {
        pinned(json!({"title":"A scene", "openedBy":AUTHOR, "state":"open", "createdAt":WRITTEN, "cast":[AUTHOR]}))
    }

    /// A signed role credits only its player. Trusting the post’s author field or
    /// forwarding arbitrary card fields would let it change the byline or reveal a sheet.
    #[test]
    fn private_bylines_require_a_unique_role_for_the_pinned_author() {
        let other = "did:plc:cccccccccccccccccccccccc";
        let id = "3k5c5oqqa2224";
        let theirs = "3k5c5oqqa2225";
        let mine = json!({"id":id, "author":AUTHOR, "name":"Name at opening"});
        let roles = json!([mine, {"id":theirs, "author":other, "name":"Other"}]);
        let render = |roles, post| {
            let mut scene = pinned_scene();
            scene.value["cast"] = json!([AUTHOR, other]);
            scene.value["memberRoles"] = roles;
            let page = Page {
                scene,
                places: vec![
                    PlacedPost {
                        place: Place { epoch: 1, seq: 1 },
                        post: Some(pinned(post)),
                    },
                    PlacedPost {
                        place: Place { epoch: 1, seq: 2 },
                        post: None,
                    },
                ],
                next: None,
            };
            PlayPage::from_page(page, BTreeMap::new(), false).map(|p| serde_json::to_value(p).unwrap())
        };
        let ic = json!({"body":"A line", "register":"in-character", "memberCharacter":id, "author":other});
        let page = render(roles.clone(), ic.clone()).expect("own role");
        assert_eq!(page["memberRoles"], roles);
        assert_eq!(page["places"][0]["memberCharacter"], id);
        assert_eq!(page["places"][0]["author"], AUTHOR);
        assert_eq!(
            page["places"][1],
            json!({"kind":"withheld", "place":{"epoch":1, "seq":2}})
        );
        let ooc = json!({"body":"A note", "register":"out-of-character"});
        assert!(
            render(roles.clone(), ooc).unwrap()["places"][0]
                .get("memberCharacter")
                .is_none()
        );
        for bad in [
            json!({"body":"A line", "register":"in-character", "memberCharacter":theirs, "author":other}),
            json!({"body":"A line", "register":"in-character"}),
            json!({"body":"A line", "register":"out-of-character", "memberCharacter":id}),
        ] {
            assert!(render(roles.clone(), bad).is_err());
        }
        for bad in [
            json!([mine, mine]),
            json!([mine, {"id":theirs, "author":"did:plc:dddddddddddddddddddddddd", "name":"Not in cast"}]),
            json!([{"id":id, "author":AUTHOR, "name":"Name at opening", "sheet":"hidden"}]),
        ] {
            assert!(render(bad, ic.clone()).is_err());
        }
    }

    /// Current assignments cannot retroactively invalidate narration or let
    /// a former character speak again. Unused names must stay off the page.
    #[test]
    fn retired_bylines_are_for_visible_admissions_not_for_new_posts() {
        let current = json!({"id":"3k5c5oqqa2223", "author":AUTHOR, "name":"New role"});
        let old = json!({"id":"3k5c5oqqa2224", "author":AUTHOR, "name":"Old name"});
        let other = json!({"id":"3k5c5oqqa2225", "author":"did:plc:cccccccccccccccccccccccc", "name":"Unseen"});
        let narration = json!({"body":"A line", "register":"in-character"});
        let mut spoken = narration.clone();
        spoken["memberCharacter"] = old["id"].clone();
        let mut scene = pinned_scene();
        scene.value["state"] = json!("closed");
        scene.value["editRevision"] = json!("3k5c5oqqa2226");
        scene.value["memberRoles"] = json!([current]);
        scene.value["memberHistory"] = json!([old, other]);
        let parsed = parse_scene(scene.value.clone()).unwrap();
        let active = parsed.member_roles.unwrap();
        let history = parsed.member_history.as_deref();
        assert!(!valid_speaker(&spoken, AUTHOR, &active));
        assert!(!valid_speaker(&narration, AUTHOR, &active));
        let mut stolen = spoken.clone();
        stolen["memberCharacter"] = other["id"].clone();
        assert!(!valid_byline(&stolen, AUTHOR, &active, history));
        let mut ambiguous = scene.value.clone();
        ambiguous["memberHistory"] = json!([current]);
        assert!(parse_scene(ambiguous).is_none());
        let page = Page {
            scene,
            places: vec![
                PlacedPost {
                    place: Place { epoch: 1, seq: 1 },
                    post: Some(pinned(narration)),
                },
                PlacedPost {
                    place: Place { epoch: 1, seq: 2 },
                    post: Some(pinned(spoken)),
                },
                PlacedPost {
                    place: Place { epoch: 1, seq: 3 },
                    post: None,
                },
            ],
            next: None,
        };
        let mut page = PlayPage::from_page(page, BTreeMap::new(), false).unwrap();
        let wire = serde_json::to_value(&page).unwrap();
        assert_eq!(wire["closed"], true);
        assert_eq!(wire["memberRoles"], json!([current]));
        assert_eq!(wire["memberHistory"], json!([old]));
        assert_eq!(wire["places"][1]["memberCharacter"], old["id"]);
        page.shorten().unwrap();
        assert_eq!(serde_json::to_value(page).unwrap()["memberHistory"], json!([]));
    }

    /// Spoofed author fields must not change the byline. Withheld places
    /// reveal neither author nor time, and older posts need no invented time.
    #[test]
    fn play_presentation_credits_the_pinned_author_only_at_visible_places() {
        let post = || {
            serde_json::json!({
                "body":"same text", "register":"out-of-character", "scene":"hidden", "author":"did:plc:bbbbbbbbbbbbbbbbbbbbbbbb"
            })
        };
        let mut dated = post();
        dated["createdAt"] = Value::from(WRITTEN);
        let place = |seq| Place { epoch: 2, seq };
        let page = PlayPage::from_page(
            Page {
                scene: pinned_scene(),
                places: vec![
                    PlacedPost {
                        place: place(4),
                        post: Some(pinned(post())),
                    },
                    PlacedPost {
                        place: place(5),
                        post: Some(pinned(dated)),
                    },
                    PlacedPost {
                        place: place(6),
                        post: None,
                    },
                ],
                next: Some(place(MAX_PLAY_SEQUENCE)),
            },
            BTreeMap::new(),
            false,
        )
        .expect("safe authorized presentation");
        let rendered = serde_json::to_value(page).expect("play wire JSON");
        assert!(
            rendered
                == serde_json::json!({"title":"A scene","places":[
            {"kind":"post","place":{"epoch":2,"seq":4},"body":"same text","register":"out-of-character","author":AUTHOR},
            {"kind":"post","place":{"epoch":2,"seq":5},"body":"same text","register":"out-of-character",
                "author":AUTHOR,"createdAt":WRITTEN},
            {"kind":"withheld","place":{"epoch":2,"seq":6}}
        ],"next":{"epoch":2,"seq":MAX_PLAY_SEQUENCE}}),
            "presentation leaked a field or lost a place"
        );
        assert!(
            PlayPage::from_page(
                Page {
                    scene: pinned_scene(),
                    places: vec![],
                    next: Some(place(MAX_PLAY_SEQUENCE + 1)),
                },
                BTreeMap::new(),
                false,
            )
            .is_err()
        );
    }

    /// An old scene record cannot hide or invent the World's current archive state.
    #[test]
    fn play_history_uses_the_reader_verdict_instead_of_scene_metadata() {
        let render = |archived: bool| {
            let mut scene = pinned_scene();
            scene.value["archived"] = json!(!archived);
            let page = Page {
                scene,
                places: vec![PlacedPost {
                    place: Place { epoch: 1, seq: 0 },
                    post: None,
                }],
                next: None,
            };
            serde_json::to_value(PlayPage::from_page(page, BTreeMap::new(), archived).unwrap()).unwrap()
        };
        let mut history = render(true);
        assert_eq!(
            history.as_object_mut().unwrap().remove("archived"),
            Some(Value::Bool(true))
        );
        assert_eq!(history, render(false));
    }

    /// A removal can arrive between preparing decisions and releasing posts.
    /// A matching result must not escape on a withheld place or a different request.
    #[test]
    fn play_rolls_require_the_matching_visible_post() {
        let place = |seq| Place { epoch: 1, seq };
        let outcome = serde_json::json!({"count":2,"sides":6,"modifier":-3,"faces":[2,1],"total":0});
        let rolls = (1..=4)
            .map(|seq| {
                (
                    place(seq),
                    Proof {
                        roll: Some(serde_json::from_value(outcome.clone()).unwrap()),
                        ..Proof::default()
                    },
                )
            })
            .collect();
        let post = |seq, request| PlacedPost {
            place: place(seq),
            post: Some(pinned(serde_json::json!({
                "body":"same text", "register":"in-character", "roll":request
            }))),
        };
        let page = Page {
            scene: pinned_scene(),
            places: vec![
                PlacedPost {
                    place: place(1),
                    post: None,
                },
                post(2, serde_json::json!({"count":2,"sides":8,"modifier":-3})),
                post(3, outcome.clone()),
                post(4, serde_json::json!({"count":2,"sides":6,"modifier":-3})),
            ],
            next: None,
        };
        let rendered = serde_json::to_value(PlayPage::from_page(page, rolls, false).expect("play page")).unwrap();
        let places = rendered["places"].as_array().unwrap();
        assert_eq!(places[0], serde_json::json!({"kind":"withheld","place":place(1)}));
        for entry in &places[1..3] {
            assert_eq!(entry["body"], "same text");
            assert!(entry.get("roll").is_none());
        }
        assert_eq!(places[3]["roll"], outcome);
    }

    /// A grant is a substitute for a role only at its matching admission.
    /// A stale ID must not reveal a name or turn an ordinary roll into an answer.
    #[test]
    fn private_scene_tools_require_matching_decisions_and_disclose_no_ids() {
        let owner = "did:plc:cccccccccccccccccccccccc";
        let grant = "3k5c5oqqa2224";
        let prompt = "3k5c5oqqa2225";
        let old = "3k5c5oqqa2226";
        let place = Place { epoch: 1, seq: 1 };
        let post = json!({
            "register":"in-character", "body":"Stay outside.", "rollPrompt":prompt,
            "roll":{"count":1, "sides":6, "modifier":0},
            "npc":{"controller":AUTHOR, "grant":grant, "author":owner, "card":"3k5c5oqqa2227",
                "revision":"3k5c5oqqa222a", "name":"Keeper"}
        });
        let result = json!({"count":1, "sides":6, "modifier":0, "faces":[3], "total":3});
        let render = |post: Option<Value>, npc: &str, request: &str, roles: &[MemberRole]| {
            let proof = Proof {
                npc_grant: Some(npc.into()),
                roll_prompt: Some(request.into()),
                roll: Some(serde_json::from_value(result.clone()).unwrap()),
            };
            let placed = PlacedPost {
                place,
                post: post.map(pinned),
            };
            PlayPlace::from_placed(placed, proof, roles, None).map(|p| serde_json::to_value(p).unwrap())
        };
        let role = json!({"id":"3k5c5oqqa222b", "name":"Usual role", "author":AUTHOR});
        let roles = [serde_json::from_value(role).unwrap()];
        assert_eq!(
            render(Some(post.clone()), grant, prompt, &roles).unwrap(),
            json!({
                "kind":"post", "place":place, "body":"Stay outside.", "author":AUTHOR, "register":"in-character",
                "npcName":"Keeper", "npcAuthor":owner, "roll":result, "answeredRoll":true
            })
        );
        assert_eq!(
            render(None, grant, prompt, &roles).unwrap(),
            json!({"kind":"withheld","place":place})
        );
        assert!(render(Some(post.clone()), old, prompt, &roles).is_err());
        let unconfirmed = render(Some(post.clone()), old, old, &[]).unwrap();
        assert!(unconfirmed.get("npcName").is_none());
        assert!(unconfirmed.get("npcAuthor").is_none());
        assert!(unconfirmed.get("answeredRoll").is_none());
        assert_eq!(unconfirmed["roll"], result);
        let mut stolen = post;
        stolen["npc"]["controller"] = json!(owner);
        assert!(render(Some(stolen), grant, prompt, &roles).is_err());
    }

    /// A malformed post must not smuggle arbitrary text into the byline or become a withheld place.
    #[test]
    fn play_presentation_rejects_malformed_admitted_post() {
        for value in [
            serde_json::json!({"body":"admitted source", "register":"unexpected"}),
            serde_json::json!({"body":"admitted source", "register":"in-character", "createdAt":"hidden"}),
        ] {
            let placed = PlacedPost {
                place: Place { epoch: 0, seq: 1 },
                post: Some(pinned(value)),
            };
            assert!(matches!(
                PlayPlace::from_placed(placed, Proof::default(), &[], None),
                Err(SceneError::Unavailable)
            ));
        }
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
