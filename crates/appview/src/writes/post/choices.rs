//! An omitted choice is ordinary play. A malformed choice must never become one.

use atproto_lexicon::validation::syntax::validate_tid;
use motet_lexicons::at_motet_pilot_scenetooldefs::Grant;
use motet_xrpc::XrpcError;
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::{Register, RollRequest};

pub(in crate::writes) fn decode_tid<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    let id = String::deserialize(input)?;
    validate_tid(&id).map_err(|_| D::Error::custom("invalid choice ID"))?;
    Ok(Some(id))
}

// The generated Grant accepts null optional pins. Reject null and duplicate
// fields before hashing a send, rather than silently changing the input.
pub(in crate::writes) fn decode_npc<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Box<Grant>>, D::Error> {
    struct Npc;

    impl<'de> Visitor<'de> for Npc {
        type Value = Grant;

        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("an NPC assignment")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Grant, A::Error> {
            let mut fields = Map::new();
            while let Some((key, value)) = map.next_entry::<String, String>()? {
                if fields.len() == 6 || fields.insert(key, Value::String(value)).is_some() {
                    return Err(A::Error::custom("unexpected NPC field"));
                }
            }
            Grant::deserialize(Value::Object(fields)).map_err(A::Error::custom)
        }
    }

    input.deserialize_map(Npc).map(Box::new).map(Some)
}

pub(in crate::writes) fn validate(
    register: Register,
    character: Option<&str>,
    npc: Option<&Grant>,
    roll: Option<&RollRequest>,
    prompt: Option<&str>,
    members_only: bool,
) -> Result<(), XrpcError> {
    if npc.is_some_and(|grant| !grant.valid(members_only) || character.is_some() || register != Register::InCharacter) {
        return Err(XrpcError::InvalidRequest("invalid NPC assignment".into()));
    }
    if prompt.is_some() && roll.is_none() {
        return Err(XrpcError::InvalidRequest("a roll request needs its dice".into()));
    }
    Ok(())
}

pub(in crate::writes) fn present(record: &Value) -> bool {
    record.get("npc").is_some() || record.get("rollPrompt").is_some()
}
