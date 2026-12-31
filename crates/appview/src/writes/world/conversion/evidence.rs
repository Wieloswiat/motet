//! The browser supplies a choice, never the receipt or the list of records to hide.

use atproto_dasl::Cid;
use atproto_identity::validation::is_valid_did_method_plc;
use atproto_lexicon::validation::syntax::{validate_did, validate_record_key};
use atproto_record::tid::Tid;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use motet_lexicons::{
    Record as _, at_motet_pilot_admission::Admission, at_motet_pilot_closing::Closing,
    at_motet_pilot_convertworld::ConvertWorldInput, at_motet_pilot_play_convertworld as host,
    at_motet_pilot_scene::Scene,
};
use motet_rules::Did;
use motet_xrpc::{XrpcError, server::Input};
use serde_json::{Map, Value};

use super::super::{invalid, turns, upstream};
use crate::outbox::cutoff::StartedClosing;

pub(super) fn revision(value: &str) -> bool {
    value.len() == 43 && URL_SAFE_NO_PAD.decode_slice(value, &mut [0; 32]) == Ok(32)
}

pub(super) fn tid(value: &str) -> Option<Tid> {
    Tid::decode(value).ok().filter(|id| id.encode() == value)
}

fn cid(value: &str) -> Result<Cid, XrpcError> {
    value
        .parse::<Cid>()
        .ok()
        .filter(|id| id.to_string() == value)
        .ok_or_else(upstream)
}

pub(super) fn command(input: &Input) -> Result<ConvertWorldInput, XrpcError> {
    const INVALID: &str = "invalid World conversion";
    let form: ConvertWorldInput = turns::command(input, INVALID)?;
    let valid = match (
        form.action.as_str(),
        form.op.as_deref(),
        form.revision.as_deref(),
        form.acknowledge,
    ) {
        ("status", None, None, None) => true,
        ("convert", Some(op), Some(rev), Some(true)) => tid(op).is_some() && revision(rev),
        ("resume", Some(op), None, None) => tid(op).is_some(),
        _ => false,
    };
    if !valid
        || !form.extra.is_empty()
        || !is_valid_did_method_plc(&form.world)
        || validate_did(&form.actor).is_err()
        || form.world == form.actor
    {
        return Err(invalid(INVALID));
    }
    Ok(form)
}

pub(super) enum Status {
    Public(String),
    Started(Box<StartedClosing>, Phase),
}

pub(super) enum Phase {
    Closing,
    Frozen { head: String, records: Value },
    MembersOnly { head: String },
}

fn valid_uri(uri: &str, world: &str) -> bool {
    let Some((repo, path)) = uri.strip_prefix("at://").and_then(|path| path.split_once('/')) else {
        return false;
    };
    repo == world
        && match path.split_once('/') {
            Some((Scene::NSID, key)) => validate_record_key(key).is_ok(),
            Some((Admission::NSID | Closing::NSID, key)) => tid(key).is_some(),
            _ => false,
        }
}

fn pins(world: &str, records: Vec<host::Pin>) -> Result<Value, XrpcError> {
    if records.len() > 2048 {
        return Err(upstream());
    }
    let mut map = Map::with_capacity(records.len());
    for pin in records {
        if !pin.extra.is_empty()
            || !valid_uri(&pin.uri, world)
            || cid(&pin.cid).is_err()
            || map.insert(pin.uri, Value::String(pin.cid)).is_some()
        {
            return Err(upstream());
        }
    }
    Ok(Value::Object(map))
}

pub(super) fn checked(value: Value, form: &ConvertWorldInput) -> Result<Status, XrpcError> {
    let reply: host::Status = turns::response_body(value)?;
    if !reply.extra.is_empty() || reply.actor != form.actor || reply.world != form.world {
        return Err(upstream());
    }
    if let Some(rev) = reply.revision {
        if reply.phase != "public"
            || !revision(&rev)
            || reply.initial.is_some()
            || reply.op.is_some()
            || reply.publication_before.is_some()
            || reply.final_cid.is_some()
            || reply.records.is_some()
        {
            return Err(upstream());
        }
        return Ok(Status::Public(rev));
    }
    let initial = reply
        .initial
        .filter(|head| head.extra.is_empty())
        .ok_or_else(upstream)?;
    let op = reply.op.filter(|op| tid(op).is_some()).ok_or_else(upstream)?;
    let phase = match (reply.phase.as_str(), reply.final_cid, reply.records) {
        ("closing", None, None) => Phase::Closing,
        ("frozen", Some(head), Some(records)) if cid(&head).is_ok() => Phase::Frozen {
            head,
            records: pins(&reply.world, records)?,
        },
        ("membersOnly", Some(head), None) if cid(&head).is_ok() => Phase::MembersOnly { head },
        _ => return Err(upstream()),
    };
    // This method acknowledges only the public -> closing policy transition.
    // The owner's settings revision is a separate compare-and-swap value.
    let receipt = StartedClosing {
        world: Did::new(reply.world),
        actor: Did::new(reply.actor),
        op,
        expected_revision: 0,
        revision: 1,
        initial_public_cid: cid(&initial.cid)?,
        initial_public_data: cid(&initial.data)?,
        initial_public_rev: tid(&initial.rev).ok_or_else(upstream)?,
        publication_before: reply
            .publication_before
            .and_then(|seq| u64::try_from(seq).ok())
            .ok_or_else(upstream)?,
    };
    Ok(Status::Started(Box::new(receipt), phase))
}
