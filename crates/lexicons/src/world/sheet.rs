//! A published sheet and an applicant's draft carry their own field definitions.
//! Neither can depend on the World's current settings.

use atproto_lexicon::validation::syntax::validate_tid;

use super::unique_fields;
use crate::application::{complete, matches_form, text};
use crate::at_motet_pilot_character::Sheet;
use crate::at_motet_pilot_worlddefs::{CharacterDraft, Config, Field, Mapping};

impl Config {
    pub(super) fn valid_sheet(&self) -> bool {
        let fields = self.sheet_fields.as_deref().unwrap_or_default();
        if !Sheet::valid_fields(fields) {
            return false;
        }
        let Some(mappings) = &self.sheet_mappings else {
            return true;
        };
        let questions = self
            .recruiting
            .as_ref()
            .and_then(|form| form.fields.as_deref())
            .unwrap_or_default();
        mappings.len() <= 11
            && mappings.iter().enumerate().all(|(i, mapping)| {
                mapping.valid(questions, fields)
                    && !mappings
                        .iter()
                        .take(i)
                        .any(|prior| prior.question == mapping.question || prior.target == mapping.target)
            })
    }
}

impl Mapping {
    fn valid(&self, questions: &[Field], fields: &[Field]) -> bool {
        if !self.extra.is_empty() || matches!(self.question.as_str(), "name" | "pace") {
            return false;
        }
        let Some(question) = questions.iter().find(|q| q.id == self.question) else {
            return false;
        };
        if self.target == "summary" {
            return question.kind != "choice";
        }
        fields
            .iter()
            .find(|f| f.id == self.target)
            .is_some_and(|field| compatible(question, field))
    }
}

// Even the longest permitted answer must fit. In 256 bytes a short answer
// can contain 128 one-byte words separated by single spaces.
fn compatible(question: &Field, field: &Field) -> bool {
    match (question.kind.as_str(), field.kind.as_str()) {
        ("number", "number" | "short" | "long") | ("short", "short") => true,
        ("short", "long") => field.limit.is_none_or(|limit| limit >= 128),
        ("long", "long") => field
            .limit
            .is_none_or(|limit| question.limit.is_some_and(|max| max <= limit)),
        ("choice", "choice") => {
            (question.multiple != Some(true) || field.multiple == Some(true))
                && question
                    .options
                    .iter()
                    .flatten()
                    .all(|value| field.options.as_ref().is_some_and(|options| options.contains(value)))
        }
        _ => false,
    }
}

impl Sheet {
    /// Check a World template before composing a character. A custom field
    /// cannot shadow the name, summary or private posting pace.
    #[must_use]
    pub fn valid_fields(fields: &[Field]) -> bool {
        unique_fields(fields)
            && fields
                .iter()
                .all(|field| !matches!(field.id.as_str(), "name" | "pace" | "summary"))
    }

    /// A custom sheet replaces all classic fields. It must include exactly one
    /// answer to each required field. Check classic text limits separately.
    #[must_use]
    pub fn valid_custom(&self) -> bool {
        match (self.fields.as_deref(), self.answers.as_deref()) {
            (None, None) => true,
            (Some(fields), Some(answers)) => {
                self.affiliation.is_none()
                    && self.age.is_none()
                    && self.appearance.is_none()
                    && self.epithet.is_none()
                    && self.homeland.is_none()
                    && self.motive.is_none()
                    && self.relationships.is_none()
                    && self.traits.is_none()
                    && Self::valid_fields(fields)
                    && matches_form(fields, answers)
                    && complete(fields, answers)
            }
            _ => false,
        }
    }
}

impl CharacterDraft {
    /// A draft may still need a shorter name or answers to required fields
    /// before the player can publish it.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.is_empty()
            && self
                .publication_key
                .as_deref()
                .is_none_or(|key| validate_tid(key).is_ok())
            && text(&self.name, 256, false)
            && self.summary.as_deref().is_none_or(|summary| text(summary, 4096, true))
            && match (self.fields.as_deref(), self.answers.as_deref()) {
                (None, None) => true,
                (Some(fields), Some(answers)) => Sheet::valid_fields(fields) && matches_form(fields, answers),
                _ => false,
            }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{CharacterDraft, Config, Sheet};

    fn template() -> Value {
        json!({
            "recruiting":{"fields":[
                {"id":"name","label":"Name","kind":"short","required":true},
                {"id":"pace","label":"Pace","kind":"short","required":true},
                {"id":"pitch","label":"Story","kind":"long","limit":128,"required":true},
                {"id":"craft","label":"Trades","kind":"choice","options":["Smith","Bard"],"multiple":true,"required":false},
                {"id":"alias","label":"Nickname","kind":"short","required":false}
            ]},
            "sheetFields":[
                {"id":"bio","label":"Biography","kind":"long","limit":128,"required":true},
                {"id":"skills","label":"Skills","kind":"choice","options":["Bard","Fisher","Smith"],"multiple":true,"required":false}
            ],
            "sheetMappings":[{"question":"pitch","target":"bio"},{"question":"craft","target":"skills"}]
        })
    }

    /// A target that cannot hold every possible answer could quietly drop
    /// choices or truncate an applicant's text after review.
    #[test]
    fn all_permitted_answers_fit_the_mapping() {
        let valid = |value| serde_json::from_value::<Config>(value).unwrap().valid();
        assert!(valid(template()));
        for (path, replacement) in [
            ("/sheetFields/0/limit", json!(127)),
            ("/recruiting/fields/2/limit", Value::Null),
            ("/sheetFields/1/options", json!(["Bard", "Fisher"])),
            ("/sheetFields/1/multiple", json!(false)),
            ("/sheetMappings/1/target", json!("summary")),
            ("/sheetMappings/0/target", json!("missing")),
            ("/sheetMappings/0/question", json!("missing")),
            ("/sheetMappings/0/question", json!("pace")),
            ("/sheetMappings/0/question", json!("name")),
            ("/sheetMappings/1", json!({"question":"alias","target":"bio"})),
            ("/sheetMappings/1", json!({"question":"pitch","target":"summary"})),
        ] {
            let mut changed = template();
            *changed.pointer_mut(path).unwrap() = replacement;
            assert!(!valid(changed), "{path}");
        }
        let mut short = template();
        short["sheetMappings"][0]["question"] = "alias".into();
        assert!(valid(short.clone()));
        short["sheetFields"][0]["limit"] = 127.into();
        assert!(!valid(short));
    }

    /// A private World can use custom sheets without enabling applications.
    /// A shared save handler must not also enable copying answers there.
    #[test]
    fn only_public_worlds_accept_mappings() {
        let mut config: Config = serde_json::from_value(template()).unwrap();
        assert!(config.can_replace(None, true));
        assert!(!config.can_replace(None, false));
        config.sheet_mappings = None;
        assert!(config.can_replace(None, false));
    }

    /// Individual limits alone would allow twelve long answers. Count bytes
    /// across all fields, including every selected choice, not characters.
    #[test]
    fn custom_sheet_answer_bytes_share_one_budget() {
        let fields = json!([
            {"id":"a","label":"Story","kind":"long","required":true},
            {"id":"b","label":"Appearance","kind":"long","required":true},
            {"id":"c","label":"Factions","kind":"choice","options":["Vo","Mi"],"multiple":true,"required":true}
        ]);
        let valid = |suffix: &str| {
            let sheet: Sheet = serde_json::from_value(json!({"fields": fields, "answers":[
                {"id":"a","value":["ñ".repeat(2048)]},
                {"id":"b","value":["ø".repeat(2046) + suffix]},
                {"id":"c","value":["Vo","Mi"]}
            ]}))
            .unwrap();
            sheet.valid_custom()
        };
        assert!(valid(""));
        assert!(!valid("a"));
    }

    /// A partial draft may omit required fields. Reusing its check unchanged
    /// on publish could accept missing answers or anonymous extra text.
    #[test]
    fn published_custom_sheets_match_their_frozen_fields() {
        let valid = |value| serde_json::from_value::<Sheet>(value).unwrap().valid_custom();
        let fields = template()["sheetFields"].take();
        let draft: CharacterDraft =
            serde_json::from_value(json!({"name":"Tern","fields":fields,"answers":[]})).unwrap();
        assert!(draft.valid());
        let mut sheet = json!({"fields":fields,"answers":[{"id":"bio","value":["Wanderer"]}]});
        assert!(valid(sheet.clone()));
        for answers in [
            Value::Null,
            json!([]),
            json!([{"id":"bio","value":["Text"],"private":"secret"}]),
            json!([{"id":"bio","value":["Text"]},{"id":"pace","value":["Daily"]}]),
            json!([{"id":"bio","value":["Text"]},{"id":"bio","value":["Again"]}]),
        ] {
            assert!(!valid(json!({"fields":fields, "answers":answers})));
        }
        for id in ["name", "pace", "summary", "skills"] {
            let mut changed = sheet.clone();
            changed["fields"][0]["id"] = id.into();
            changed["answers"][0]["id"] = id.into();
            assert!(!valid(changed));
        }
        sheet["age"] = "22".into();
        assert!(!valid(sheet));
    }
}
