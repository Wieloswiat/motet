//! Validate owner edits, projected configuration and form snapshots the same way.

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_datetime, validate_did, validate_language, validate_record_key};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::application::text;
use crate::at_motet_pilot_play_manageworld::ManageWorldInput;
use crate::at_motet_pilot_worlddefs::{Config, Details, Field, Recruiting, Theme};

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
                    op.len() <= 128 && validate_record_key(op).is_ok() && text(revision, 512, false) && details.valid()
                }
                _ => false,
            }
    }
}

impl Details {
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
            && self.theme.as_ref().is_none_or(Theme::valid)
    }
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
    }
}
