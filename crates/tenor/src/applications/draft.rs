//! A submission opts in to this exact mapping. Do not copy answers just
//! because the World reused an application ID on its character sheet.

use motet_lexicons::at_motet_pilot_worlddefs::{Answer, CharacterDraft, Config};

use crate::spaces::SpaceError;

pub(super) fn snapshot(config: &Config, answers: &[Answer]) -> Result<CharacterDraft, SpaceError> {
    let answer = |id: &str| answers.iter().find(|answer| answer.id == id);
    let mapped = |target: &str| {
        let mapping = config.sheet_mappings.as_ref()?.iter().find(|m| m.target == target)?;
        answer(&mapping.question)
    };
    let name = answer("name")
        .and_then(|a| a.value.first())
        .ok_or_else(|| SpaceError::Invalid("missing character name".into()))?;
    let summary = if config.sheet_mappings.is_none() {
        config
            .recruiting
            .as_ref()
            .and_then(|form| form.fields.as_ref())
            .filter(|questions| questions.iter().any(|q| q.id == "pitch" && q.kind != "choice"))
            .and_then(|_| answer("pitch"))
    } else {
        mapped("summary")
    };
    let answers = config.sheet_fields.as_ref().map(|fields| {
        fields
            .iter()
            .filter_map(|field| {
                let source = mapped(&field.id)?;
                Some(Answer {
                    id: field.id.clone(),
                    value: source.value.clone(),
                    extra: serde_json::Map::new(),
                })
            })
            .collect()
    });
    Ok(CharacterDraft {
        publication_key: None,
        name: name.clone(),
        summary: summary.and_then(|a| a.value.first()).cloned(),
        fields: config.sheet_fields.clone(),
        answers,
        extra: serde_json::Map::new(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Treating an empty selection as omitted could retain an answer the
    /// applicant never agreed to keep, including a choice named pitch.
    #[test]
    fn only_a_text_pitch_with_no_explicit_mapping_becomes_the_default_summary() {
        let mut config: Config = serde_json::from_value(json!({"recruiting":{"fields":[
            {"id":"name","label":"Name","kind":"short","required":true},
            {"id":"pace","label":"Pace","kind":"short","required":true},
            {"id":"pitch","label":"Story","kind":"long","required":true}
        ]}}))
        .unwrap();
        let answers: Vec<Answer> = serde_json::from_value(json!([
            {"id":"pitch","value":["Rain"]}, {"id":"pace","value":["Weekly"]}, {"id":"name","value":["Tern"]}
        ]))
        .unwrap();
        let classic = snapshot(&config, &answers).unwrap();
        assert_eq!(classic.summary.as_deref(), Some("Rain"));
        assert!(classic.fields.is_none() && classic.answers.is_none());
        config.sheet_mappings = Some(Vec::new());
        assert!(snapshot(&config, &answers).unwrap().summary.is_none());
        config.sheet_mappings = None;
        let fields = config.recruiting.as_mut().unwrap().fields.as_mut().unwrap();
        fields[2] = serde_json::from_value(json!({
            "id":"pitch","label":"Weather","kind":"choice","options":["Rain","Sun"],"required":true
        }))
        .unwrap();
        assert!(snapshot(&config, &answers).unwrap().summary.is_none());
    }
}
