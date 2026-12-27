//! Validate owner edits, projected configuration and form snapshots the same way.

mod sheet;
mod theme;

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{
    validate_datetime, validate_did, validate_language, validate_record_key, validate_tid,
};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::application::text;
use crate::at_motet_pilot_play_manageworld::ManageWorldInput;
use crate::at_motet_pilot_theme::Theme as SavedTheme;
use crate::at_motet_pilot_worlddefs::{Config, Details, Field, Place, Recruiting, Theme};

impl ManageWorldInput {
    /// A read never carries an operation ID. A write must identify exactly the
    /// version the owner saw, even when the editor only changed the theme.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.is_empty()
            && validate_did(&self.world).is_ok()
            && match (self.action.as_str(), &self.op, &self.revision, &self.details) {
                ("get", None, None, None) => true,
                ("save", Some(op), Some(revision), Some(details)) => {
                    valid_change(op, revision)
                        && details.valid()
                        && details
                            .config
                            .as_ref()
                            .is_none_or(|c| c.archived.is_none() && c.fits_record())
                }
                ("archive" | "reopen", Some(op), Some(revision), None) => valid_change(op, revision),
                _ => false,
            }
    }
}

fn valid_change(op: &str, revision: &str) -> bool {
    op.len() <= 128 && validate_record_key(op).is_ok() && text(revision, 512, false)
}

impl Details {
    /// Current members see the profile and table preferences, not the GM form.
    #[must_use]
    pub fn member_overview(mut self) -> Self {
        self.extra.clear();
        if let Some(config) = &mut self.config {
            // Construct a closed set of player-facing fields. Adding an owner
            // setting must force a decision here, not broaden the audience.
            let Config {
                announcement,
                archived,
                arcs,
                locations,
                recruiting,
                sheet_fields,
                sheet_mappings,
                content: _,
                genre: _,
                language: _,
                never: _,
                off_screen: _,
                pace: _,
                post_length: _,
                rules: _,
                system: _,
                tags: _,
                theme: _,
                extra,
            } = config;
            *announcement = None;
            *archived = None;
            *arcs = None;
            *locations = None;
            *recruiting = None;
            *sheet_fields = None;
            *sheet_mappings = None;
            extra.clear();
        }
        self
    }

    /// A beta group may have public About text but no legacy recruitment policy.
    #[must_use]
    pub fn valid_profile(name: &str, description: Option<&str>) -> bool {
        text(name, 640, false) && name.graphemes(true).count() <= 64 && valid_description(description)
    }

    /// Older Worlds allowed names up to 640 bytes. Their owners must still
    /// be able to open the editor to shorten them. New saves use `valid`.
    #[must_use]
    pub fn readable(&self) -> bool {
        self.valid()
            || (self.config.is_none()
                && self.join_policy == "invite"
                && self.extra.is_empty()
                && self.display_name.len() <= 640
                && !self.display_name.trim().is_empty()
                && !self.display_name.chars().any(char::is_control)
                && valid_description(self.description.as_deref()))
    }

    /// An approval form must be possible to fill in and unambiguous to review.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.is_empty()
            && Self::valid_profile(&self.display_name, self.description.as_deref())
            && self.config.as_ref().is_none_or(Config::valid)
            && match self.join_policy.as_str() {
                "open" | "invite" => true,
                "approval" => self
                    .config
                    .as_ref()
                    .and_then(|config| config.recruiting.as_ref())
                    .and_then(|form| form.fields.as_deref())
                    .is_some_and(valid_application_fields),
                _ => false,
            }
    }
}

fn valid_description(description: Option<&str>) -> bool {
    description.is_none_or(|v| text(v, 8000, true) && v.graphemes(true).count() <= 2000)
}

impl Config {
    /// Unknown extensions are not a safe input to an editor or theme compiler.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.is_empty()
            && self
                .language
                .as_deref()
                .is_none_or(|v| v.len() <= 35 && validate_language(v).is_ok())
            && [&self.genre, &self.system, &self.pace, &self.post_length]
                .into_iter()
                .flatten()
                .all(|v| text(v, 160, false))
            && [&self.content, &self.off_screen, &self.never, &self.tags]
                .into_iter()
                .flatten()
                .all(|v| unique_labels(v))
            && self.rules.as_deref().is_none_or(|v| text(v, 8000, true))
            && self.recruiting.as_ref().is_none_or(Recruiting::valid)
            && self.valid_sheet()
            && self.theme.as_ref().is_none_or(Theme::valid)
            && self.announcement.as_ref().is_none_or(|notice| {
                notice.extra.is_empty() && text(&notice.title, 240, false) && text(&notice.body, 3000, true)
            })
            && self.valid_places()
    }

    fn valid_places(&self) -> bool {
        let locations = self.locations.as_deref().unwrap_or_default();
        let arcs = self.arcs.as_deref().unwrap_or_default();
        if locations.len() > 48 || arcs.len() > 48 {
            return false;
        }
        let mut ids = std::collections::HashSet::with_capacity(locations.len() + arcs.len());
        locations.iter().chain(arcs).all(|place| {
            place.extra.is_empty()
                && validate_tid(&place.id).is_ok()
                && ids.insert(&place.id)
                && text(&place.name, 160, false)
                && place.description.as_deref().is_none_or(|v| text(v, 480, true))
        })
    }

    // The AppView bounds the entire PostgreSQL JSON record at 96 KiB. Count
    // escaped bytes on saves. Reserve 2 KiB for the envelope and jsonb's
    // spaces after separators, plus 1 KiB for sheet choices and mappings.
    fn fits_record(&self) -> bool {
        let kib = if self.sheet_fields.is_some() || self.sheet_mappings.is_some() {
            93
        } else {
            94
        };
        serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= kib * 1024)
    }

    /// Check a validated save against the current settings on the World writer.
    /// Existing scenes must keep their references, even after archival or rename.
    #[must_use]
    pub fn can_replace(&self, current: Option<&Self>, public: bool) -> bool {
        if !public
            && (self.announcement.is_some()
                || self.locations.is_some()
                || self.arcs.is_some()
                || self.sheet_mappings.is_some())
        {
            return false;
        }
        current.is_none_or(|old| {
            preserves_ids(old.locations.as_deref(), self.locations.as_deref())
                && preserves_ids(old.arcs.as_deref(), self.arcs.as_deref())
        })
    }
}

fn preserves_ids(current: Option<&[Place]>, next: Option<&[Place]>) -> bool {
    current
        .unwrap_or_default()
        .iter()
        .all(|place| next.is_some_and(|places| places.iter().any(|entry| entry.id == place.id)))
}

fn unique_labels(labels: &[String]) -> bool {
    labels.len() <= 12
        && labels.iter().enumerate().all(|(i, label)| {
            text(label, 96, false) && !labels.iter().take(i).any(|prior| prior.eq_ignore_ascii_case(label))
        })
}

impl Recruiting {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.title.as_deref().is_none_or(|v| text(v, 240, false))
            && self.notice.as_deref().is_none_or(|v| text(v, 3000, true))
            && self.seats.is_none_or(|n| (0..=100).contains(&n))
            && self
                .closes_at
                .as_deref()
                .is_none_or(|v| validate_datetime(v, ValidateFlags::empty()).is_ok())
            && self.fields.as_deref().is_none_or(unique_fields)
    }
}

fn unique_fields(fields: &[Field]) -> bool {
    fields.len() <= 12
        && fields
            .iter()
            .enumerate()
            .all(|(i, field)| field.valid() && !fields.iter().take(i).any(|prior| prior.id == field.id))
}

pub(super) fn valid_application_fields(fields: &[Field]) -> bool {
    unique_fields(fields)
        && fields.iter().any(|f| f.id == "name" && f.kind == "short" && f.required)
        && fields.iter().any(|f| {
            f.id == "pace" && matches!(f.kind.as_str(), "short" | "choice") && f.required && f.multiple != Some(true)
        })
}

impl Field {
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.id.len() <= 36
            && self.id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            && text(&self.label, 160, false)
            && self.hint.as_deref().is_none_or(|v| text(v, 320, false))
            && self.limit.is_none_or(|n| self.kind == "long" && (1..=600).contains(&n))
            && match self.kind.as_str() {
                "choice" => self.options.as_ref().is_some_and(|options| {
                    !options.is_empty() && (self.multiple != Some(true) || options.len() > 1) && unique_labels(options)
                }),
                "short" | "long" | "number" => self.multiple.is_none() && self.options.is_none(),
                _ => false,
            }
    }
}

fn colour(value: &str) -> bool {
    value.len() == 7
        && value
            .strip_prefix('#')
            .is_some_and(|v| v.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl SavedTheme {
    #[must_use]
    pub fn valid(&self) -> bool {
        text(&self.name, 640, false) && self.theme.valid()
    }
}

impl Theme {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.primary.as_deref().is_none_or(colour)
            && self.secondary.as_deref().is_none_or(colour)
            && matches!(
                self.preset.as_str(),
                "motet" | "neon" | "ashfall" | "vellum" | "hollow" | "ledger" | "kepler"
            )
            && self.mode.as_deref().is_none_or(|v| matches!(v, "light" | "dark"))
            && self.reading.as_deref().is_none_or(|v| matches!(v, "serif" | "sans"))
            && self
                .corner
                .as_deref()
                .is_none_or(|v| matches!(v, "round" | "squircle" | "bevel" | "square"))
            && self
                .ornament
                .as_deref()
                .is_none_or(|v| matches!(v, "none" | "rule" | "fade" | "filigree" | "segment"))
            && self
                .finish
                .as_deref()
                .is_none_or(|v| matches!(v, "matte" | "satin" | "sheen"))
            && self
                .density
                .as_deref()
                .is_none_or(|v| matches!(v, "comfortable" | "standard" | "compact"))
            && self
                .paragraphs
                .as_deref()
                .is_none_or(|v| matches!(v, "spaced" | "indented"))
            && self.display.as_deref().is_none_or(|v| {
                matches!(
                    v,
                    "motet"
                        | "motet-condensed"
                        | "source-serif"
                        | "oxanium"
                        | "big-shoulders-stencil"
                        | "cormorant"
                        | "grenze-gotisch"
                        | "archivo"
                        | "mono"
                )
            })
            && self.advanced.as_ref().is_none_or(|v| v.valid(self.ornament.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Config, ManageWorldInput};

    fn config(value: Value) -> Config {
        serde_json::from_value(value).unwrap()
    }

    // A replacement that only checks active entries could recycle an archived location's ID as an arc.
    #[test]
    fn archival_and_renames_keep_each_scene_reference_in_its_original_list() {
        let dock = json!({"id": "3jzfcijpj2z2a", "name": "Docks"});
        let storm = json!({"id": "3jzfcijpj2z2b", "name": "Storm"});
        let original = config(json!({"locations": [dock], "arcs": [storm]}));
        let archived = config(json!({
            "locations": [{"id": dock["id"], "name": "Old docks", "archived": true}], "arcs": [storm]
        }));
        assert!(original.valid() && archived.valid());
        assert!(archived.can_replace(Some(&original), true));
        assert!(original.can_replace(Some(&archived), true));
        for next in [
            json!({"locations": [dock]}),
            json!({"arcs": [storm]}),
            json!({"locations": [storm], "arcs": [dock]}),
        ] {
            assert!(!config(next).can_replace(Some(&archived), true));
        }
    }

    // A shared owner procedure is not permission to attach public notices to private settings.
    #[test]
    fn only_a_public_world_can_configure_scene_choices_and_an_announcement() {
        for value in [
            json!({"locations": [{"id": "3jzfcijpj2z2a", "name": "Docks"}]}),
            json!({"arcs": [{"id": "3jzfcijpj2z2a", "name": "Storm"}]}),
            json!({"announcement": {"title": "Next session", "body": "Thursday\nat noon"}}),
        ] {
            let next = config(value);
            assert!(next.valid() && next.can_replace(None, true));
            assert!(!next.can_replace(None, false));
        }
        assert!(config(json!({"rules": "Take turns."})).can_replace(None, false));
    }

    // Deserialization alone admits ambiguous references, unknown private fields and overlong UTF-8.
    #[test]
    fn public_scene_choices_and_announcements_are_unambiguous_and_bounded() {
        let id = "3jzfcijpj2z2a";
        let dock = json!({"id": id, "name": "Docks"});
        for value in [
            json!({"locations": [dock, dock]}),
            json!({"locations": [dock], "arcs": [dock]}),
            json!({"locations": [{"id": "dock", "name": "Docks"}]}),
            json!({"locations": [{"id": id, "name": "Docks", "notes": "Secret"}]}),
            json!({"arcs": [{"id": id, "name": "Docks "}]}),
            json!({"arcs": [{"id": id, "name": "Docks", "description": "é".repeat(241)}]}),
            json!({"announcement": {"title": "Soon", "body": " "}}),
            json!({"announcement": {"title": "Now", "body": "Hi", "private": true}}),
        ] {
            assert!(!config(value).valid());
        }
    }

    // Counting unescaped text would publish a record the public projection cannot display.
    #[test]
    fn a_full_directory_must_fit_the_public_record_after_json_escaping() {
        let directory = |range: std::ops::Range<u8>, description: &str| {
            range
                .map(|i| {
                    let id = format!("3aaaaaaaaaa{}{}", char::from(b'a' + i / 26), char::from(b'a' + i % 26));
                    json!({"id": id, "name": format!("Wharf {i}"), "description": description})
                })
                .collect::<Vec<_>>()
        };
        let save = |description: &str| -> ManageWorldInput {
            serde_json::from_value(json!({
                "world": "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "action": "save", "revision": "first", "op": "settings",
                "details": {"displayName": "Harbour", "joinPolicy": "invite", "config": {
                    "locations": directory(0..48, description), "arcs": directory(48..96, description),
                    "announcement": {"title": "Sailing", "body": "a".repeat(3000)}
                }}
            }))
            .unwrap()
        };
        assert!(save(&"a".repeat(480)).valid());
        assert!(!save(&"\"".repeat(480)).valid());
        assert!(!config(json!({"locations": directory(0..49, "Pier")})).valid());
        assert!(!config(json!({"arcs": directory(0..49, "Pier")})).valid());
    }
}
