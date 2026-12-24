//! The same privacy and form checks apply on both sides of the World RPC.

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_datetime, validate_did, validate_record_key, validate_tid};

use crate::at_motet_pilot_play_applications::ApplicationsInput;
use crate::at_motet_pilot_worlddefs::{Answer, Application, Field};

fn member(did: &str) -> bool {
    validate_did(did).is_ok() && validate_record_key(did).is_ok()
}

pub(super) fn text(value: &str, max_bytes: usize, multiline: bool) -> bool {
    (1..=max_bytes).contains(&value.len())
        && value.trim() == value
        && value
            .chars()
            .all(|c| !c.is_control() || (multiline && matches!(c, '\t' | '\r' | '\n')))
}

impl ApplicationsInput {
    /// Reject ambiguous targets, missing preconditions and unrelated fields.
    /// Only the World can check a submission against the live form.
    #[must_use]
    pub fn valid(&self) -> bool {
        let action = self.action.as_str();
        let review = matches!(action, "accept" | "decline" | "revise");
        if !review && !matches!(action, "status" | "list" | "join" | "submit" | "withdraw") {
            return false;
        }
        self.extra.is_empty()
            && validate_did(&self.world).is_ok()
            && self.member.is_some() == review
            && self.member.as_ref().is_none_or(|did| did != &self.world && member(did))
            && self.cursor.as_deref().is_none_or(|did| action == "list" && member(did))
            && self.op.is_none() == matches!(action, "status" | "list")
            && self
                .op
                .as_deref()
                .is_none_or(|op| op.len() <= 128 && validate_record_key(op).is_ok())
            && self.revision.is_some() == matches!(action, "join" | "submit" | "accept")
            && self.revision.as_deref().is_none_or(|rev| text(rev, 512, false))
            && (action == "submit" || self.version.is_some() == (review || action == "withdraw"))
            && self
                .version
                .as_deref()
                .is_none_or(|version| validate_tid(version).is_ok())
            && self.answers.is_some() == (action == "submit")
            && self.answers.as_deref().is_none_or(valid_answers)
            && (action == "decline" || self.note.is_some() == (action == "revise"))
            && self.note.as_deref().is_none_or(|note| text(note, 1000, true))
    }
}

impl Application {
    /// An active application must include the exact fields it answers. A
    /// terminal decision must carry neither those fields nor their answers.
    #[must_use]
    pub fn valid(&self) -> bool {
        if !self.extra.is_empty()
            || !member(&self.member)
            || !text(&self.revision, 512, false)
            || validate_tid(&self.version).is_err()
            || validate_datetime(&self.updated_at, ValidateFlags::empty()).is_err()
            || self.note.as_deref().is_some_and(|note| !text(note, 1000, true))
        {
            return false;
        }
        match (self.status.as_str(), self.fields.as_deref(), self.answers.as_deref()) {
            ("pending" | "revise", Some(fields), Some(answers)) => {
                self.note.is_some() == (self.status == "revise")
                    && crate::valid_application_fields(fields)
                    && valid_answers(answers)
                    && fields
                        .iter()
                        .all(|field| !field.required || answers.iter().any(|a| a.id == field.id))
                    && answers.iter().all(|answer| {
                        fields
                            .iter()
                            .find(|f| f.id == answer.id)
                            .is_some_and(|field| matches_field(answer, field))
                    })
            }
            ("declined", None, None) => true,
            ("accepted" | "withdrawn", None, None) => self.note.is_none(),
            _ => false,
        }
    }
}

fn valid_answers(answers: &[Answer]) -> bool {
    answers.len() <= 12
        && answers.iter().enumerate().all(|(index, answer)| {
            answer.extra.is_empty()
                && (1..=36).contains(&answer.id.len())
                && !answers.iter().take(index).any(|prior| prior.id == answer.id)
                && (1..=12).contains(&answer.value.len())
                && answer.value.iter().all(|value| text(value, 4096, true))
        })
        && answers
            .iter()
            .flat_map(|answer| &answer.value)
            .map(String::len)
            .sum::<usize>()
            <= 8192
}

fn matches_field(answer: &Answer, field: &Field) -> bool {
    let values = &answer.value;
    if field.kind == "choice" {
        return (field.multiple == Some(true) || values.len() == 1)
            && field.options.as_ref().is_some_and(|options| {
                values.iter().enumerate().all(|(index, value)| {
                    options.contains(value) && !values.iter().take(index).any(|prior| prior == value)
                })
            });
    }
    let [value] = values.as_slice() else {
        return false;
    };
    match field.kind.as_str() {
        "short" => text(value, 256, false),
        "long" => field
            .limit
            .is_none_or(|limit| usize::try_from(limit).is_ok_and(|words| value.split_whitespace().count() <= words)),
        "number" => {
            let digits = value.strip_prefix('-').unwrap_or(value);
            (1..=15).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn application() -> Value {
        json!({
            "member":"did:plc:applicant", "revision":"form-1", "version":"3lh4w2jshms2a",
            "status":"pending", "updatedAt":"2026-12-01T00:00:00Z",
            "fields":[
                {"id":"name","label":"Name","kind":"short","required":true},
                {"id":"pace","label":"Pace","kind":"choice","options":["Daily","Weekly"],"required":true},
                {"id":"years","label":"Years","kind":"number","required":false},
                {"id":"pitch","label":"Pitch","kind":"long","limit":2,"required":false}
            ],
            "answers":[
                {"id":"name","value":["Tamsin"]}, {"id":"pace","value":["Weekly"]},
                {"id":"years","value":["2"]}, {"id":"pitch","value":["The heir"]}
            ]
        })
    }

    fn valid(value: Value) -> bool {
        serde_json::from_value::<Application>(value)
            .expect("application shape")
            .valid()
    }

    /// A reviewer must see one unambiguous answer for each required field.
    /// A permissive parser could accept duplicate IDs or an unoffered choice.
    #[test]
    fn submissions_match_their_own_fields() {
        assert!(valid(application()));
        for (index, replacement) in [
            (0, json!({"id":"name","value":["ü".repeat(129)]})),
            (1, json!({"id":"name","value":["Another name"]})),
            (1, json!({"id":"pace","value":["Hourly"]})),
            (1, json!({"id":"pace","value":["Weekly","Daily"]})),
            (2, json!({"id":"extra","value":["x"]})),
            (2, json!({"id":"years","value":["2e5"]})),
            (3, json!({"id":"pitch","value":["One two\nthree"]})),
        ] {
            let mut changed = application();
            changed["answers"][index] = replacement;
            assert!(!valid(changed));
        }
        let mut missing = application();
        missing["answers"].as_array_mut().expect("answers").remove(0);
        assert!(!valid(missing));
    }

    /// A stale reply after withdrawal or a decision must not pass through
    /// the AppView with a previous version's private fields still attached.
    #[test]
    fn terminal_decisions_cannot_smuggle_answers() {
        for decision in ["accepted", "declined", "withdrawn"] {
            let mut reply = application();
            reply["status"] = decision.into();
            assert!(!valid(reply.clone()));
            reply["fields"] = Value::Null;
            assert!(!valid(reply.clone()));
            reply["answers"] = Value::Null;
            assert!(valid(reply));
        }
    }
}
