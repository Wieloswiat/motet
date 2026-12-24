//! Check authored engine values before publication and again on reads. The
//! generated types keep unknown fields and represent enum values as strings.

use svgtypes::{PathParser, PathSegment};

use super::colour;
use crate::at_motet_pilot_worlddefs::{
    ThemeAdvanced, ThemeComposition, ThemeCustom, ThemeImagery, ThemeMaterial, ThemeOrnament, ThemePalette, ThemePath,
    ThemeRoles, ThemeShape, ThemeTypography,
};

impl ThemeAdvanced {
    pub(super) fn valid(&self, ornament: Option<&str>) -> bool {
        self.extra.is_empty()
            && self.palette.as_ref().is_none_or(ThemePalette::valid)
            && self.material.as_ref().is_none_or(ThemeMaterial::valid)
            && self.shape.as_ref().is_none_or(ThemeShape::valid)
            && self.ornament.as_ref().is_none_or(|o| o.valid(ornament))
            && self.typography.as_ref().is_none_or(ThemeTypography::valid)
            && self.icons.as_ref().is_none_or(|icons| {
                icons.extra.is_empty()
                    && icons
                        .style
                        .as_deref()
                        .is_none_or(|v| matches!(v, "outlined" | "rounded" | "sharp"))
                    && icons.weight.is_none_or(|v| (200..=600).contains(&v))
            })
            && self.motion.as_ref().is_none_or(|motion| {
                motion.extra.is_empty()
                    && motion
                        .character
                        .as_deref()
                        .is_none_or(|v| matches!(v, "standard" | "crisp" | "soft" | "eerie"))
            })
            && self.composition.as_ref().is_none_or(ThemeComposition::valid)
            && self.imagery.as_ref().is_none_or(ThemeImagery::valid)
            && self
                .chrome
                .as_ref()
                .is_none_or(|chrome| chrome.extra.is_empty() && chrome.tint.is_none_or(|v| (0..=8).contains(&v)))
    }
}

impl ThemePalette {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.neutral.as_deref().is_none_or(colour)
            && self.scheme.as_deref().is_none_or(|v| {
                matches!(
                    v,
                    "neutral" | "tonal" | "vibrant" | "expressive" | "fidelity" | "monochrome"
                )
            })
            && self.chroma.is_none_or(|v| (0..=200).contains(&v))
            && self.temperature.is_none_or(|v| (-100..=100).contains(&v))
            && self.depth.as_ref().is_none_or(|depth| {
                depth.extra.is_empty()
                    && depth.light.is_none_or(|v| (-2..=2).contains(&v))
                    && depth.dark.is_none_or(|v| (-2..=2).contains(&v))
            })
            && self.overrides.as_ref().is_none_or(|roles| {
                roles.extra.is_empty()
                    && roles.light.as_ref().is_none_or(ThemeRoles::valid)
                    && roles.dark.as_ref().is_none_or(ThemeRoles::valid)
            })
    }
}

impl ThemeRoles {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && [
                &self.ink,
                &self.ink_muted,
                &self.line_strong,
                &self.accent,
                &self.on_accent,
                &self.accent_ink,
                &self.on_accent_soft,
                &self.ornament,
                &self.focus,
                &self.canvas,
                &self.surface,
                &self.surface_raised,
                &self.accent_soft,
                &self.ornament_soft,
            ]
            .into_iter()
            .flatten()
            .all(|v| colour(v))
    }
}

impl ThemeMaterial {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.grain.is_none_or(|v| (0..=4).contains(&v))
            && self.tint.is_none_or(|v| (0..=12).contains(&v))
            && self.edge.is_none_or(|v| (0..=2).contains(&v))
            && self.shadow.is_none_or(|v| (0..=2).contains(&v))
            && self
                .sheet
                .as_deref()
                .is_none_or(|v| matches!(v, "solid" | "veil" | "frosted"))
    }
}

impl ThemeShape {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.scale.is_none_or(|v| (0..=150).contains(&v))
            && self
                .profile
                .as_deref()
                .is_none_or(|v| matches!(v, "even" | "cut" | "clipped"))
            && self
                .border
                .as_deref()
                .is_none_or(|v| matches!(v, "none" | "hairline" | "rule" | "heavy"))
            && self.tone.as_deref().is_none_or(|v| matches!(v, "neutral" | "ornament"))
            && self.frame.as_deref().is_none_or(|v| matches!(v, "none" | "double"))
    }
}

impl ThemeTypography {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.case.as_deref().is_none_or(|v| matches!(v, "none" | "upper"))
            && self.tracking.is_none_or(|v| (-40..=160).contains(&v))
            && self.weight.is_none_or(|v| (100..=900).contains(&v))
            && self.names.as_deref().is_none_or(|v| matches!(v, "ui" | "display"))
            && self
                .numerals
                .as_deref()
                .is_none_or(|v| matches!(v, "proportional" | "tabular" | "oldstyle"))
    }
}

impl ThemeComposition {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self
                .post
                .as_deref()
                .is_none_or(|v| matches!(v, "open" | "card" | "dossier" | "log"))
            && self
                .portrait
                .as_deref()
                .is_none_or(|v| matches!(v, "gutter" | "inline" | "none"))
            && self.names.as_deref().is_none_or(|v| matches!(v, "plain" | "plate"))
            && self.plate.as_deref().is_none_or(|v| matches!(v, "ink" | "accent"))
    }
}

impl ThemeImagery {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self
                .placement
                .as_deref()
                .is_none_or(|v| matches!(v, "continuous" | "backdrop" | "header"))
            && self
                .title
                .as_deref()
                .is_none_or(|v| matches!(v, "page" | "art" | "hidden"))
            && self
                .title_backing
                .as_deref()
                .is_none_or(|v| matches!(v, "shade" | "halo" | "none"))
            && self.dominant.as_deref().is_none_or(colour)
            && self
                .range
                .as_ref()
                .is_none_or(|pair| pair.len() == 2 && pair.iter().all(|v| colour(v)))
            && self
                .focus
                .as_ref()
                .is_none_or(|pair| pair.len() == 2 && pair.iter().all(|v| (0..=100).contains(v)))
            && self.treatments.as_ref().is_none_or(|t| {
                t.extra.is_empty()
                    && [t.veil, t.vignette, t.duotone, t.blur, t.parallax]
                        .into_iter()
                        .flatten()
                        .all(|v| (0..=100).contains(&v))
            })
    }
}

impl ThemeOrnament {
    fn valid(&self, set: Option<&str>) -> bool {
        self.extra.is_empty()
            && self
                .level
                .is_none_or(|v| (0..=3).contains(&v) && (v == 0 || set != Some("none")))
            && self
                .edge
                .as_deref()
                .is_none_or(|v| matches!(v, "fade" | "straight" | "torn" | "burned" | "arch"))
            && self.custom.as_ref().is_none_or(ThemeCustom::valid)
    }
}

impl ThemeCustom {
    fn valid(&self) -> bool {
        // The compiler can mirror each path and repeat a corner on four sides.
        let mut remaining = 12_000;
        for vector in [&self.motif, &self.corner, &self.flank].into_iter().flatten() {
            if !vector.extra.is_empty()
                || vector.vb.len() != 2
                || !vector.vb.iter().all(|v| (1..=512).contains(v))
                || !(1..=16).contains(&vector.p.len())
            {
                return false;
            }
            for path in &vector.p {
                if path.d.len() > remaining || !path.valid() {
                    return false;
                }
                remaining -= path.d.len();
            }
        }
        self.extra.is_empty()
    }
}

impl ThemePath {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && self.stroke.is_none_or(|v| (1..=800).contains(&v))
            && self.rule.as_deref().is_none_or(|v| v == "evenodd")
            && self.d.len() <= 4000
            && self.d.starts_with(['M', 'm'])
            // The engine embeds d verbatim in an SVG attribute inside a CSS URL.
            && self.d.bytes().all(|b| b"MmLlHhVvCcSsQqTtAaZz0123456789eE.,+- ".contains(&b))
            && self.d.split(',').skip(1).all(starts_number)
            && PathParser::from(self.d.as_str()).all(|part| part.is_ok_and(bounded))
    }
}

// The parser tolerates a trailing comma even without a following number.
fn starts_number(tail: &str) -> bool {
    tail.trim_start_matches(' ')
        .starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))
}

fn bounded(segment: PathSegment) -> bool {
    let within = |n: f64| n.abs() <= 1_000_000.0;
    match segment {
        PathSegment::MoveTo { x, y, .. }
        | PathSegment::LineTo { x, y, .. }
        | PathSegment::SmoothQuadratic { x, y, .. } => within(x) && within(y),
        PathSegment::HorizontalLineTo { x: n, .. } | PathSegment::VerticalLineTo { y: n, .. } => within(n),
        PathSegment::CurveTo {
            x1, y1, x2, y2, x, y, ..
        } => [x1, y1, x2, y2, x, y].into_iter().all(within),
        PathSegment::SmoothCurveTo {
            x2: cx, y2: cy, x, y, ..
        }
        | PathSegment::Quadratic {
            x1: cx, y1: cy, x, y, ..
        } => [cx, cy, x, y].into_iter().all(within),
        PathSegment::EllipticalArc {
            rx,
            ry,
            x_axis_rotation,
            x,
            y,
            ..
        } => rx >= 0.0 && ry >= 0.0 && [rx, ry, x_axis_rotation, x, y].into_iter().all(within),
        PathSegment::ClosePath { .. } => true,
    }
}

#[cfg(test)]
mod tests {
    use atproto_lexicon::validation::{ValidateFlags, validate_record};
    use serde_json::{Value, json};

    use crate::at_motet_pilot_play_manageworld::ManageWorldInput;
    use crate::at_motet_pilot_worldconfig::WorldConfig;
    use crate::{Record as _, catalog};

    fn save(theme: &Value) -> ManageWorldInput {
        serde_json::from_value(json!({
            "world": "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "action": "save", "revision": "first", "op": "settings",
            "details": {"displayName": "Harbour", "joinPolicy": "invite", "config": {"theme": theme}}
        }))
        .unwrap()
    }

    // A renamed field, lost zero or new default can change the appearance of an existing World on its next save.
    #[test]
    fn legacy_and_authored_themes_survive_a_world_save_and_projected_read() {
        let legacy = json!({
            "preset": "vellum", "ornament": "filigree", "mode": "dark", "primary": "#0088Ac", "secondary": "#ffCC00",
            "density": "comfortable", "corner": "round", "finish": "matte", "display": "source-serif",
            "reading": "sans", "paragraphs": "indented"
        });
        let mut authored = legacy.clone();
        authored["advanced"] = json!({
            "palette": {"chroma": 200, "temperature": -100, "depth": {"dark": -2, "light": 2},
                "overrides": {"light": {"inkMuted": "#121212"}, "dark": {"onAccentSoft": "#EDCBA9"}}},
            "typography": {"weight": 100, "tracking": -40, "case": "upper", "numerals": "oldstyle"},
            "shape": {"scale": 0, "frame": "double", "tone": "ornament"}, "chrome": {"tint": 8},
            "icons": {"style": "sharp", "weight": 600}, "motion": {"character": "soft"},
            "material": {"grain": 4, "mica": false}, "composition": {"post": "log", "names": "plate"},
            "ornament": {"level": 3, "edge": "torn", "dropCap": true, "custom": {"motif": {
                "vb": [168, 28], "p": [
                    {"d": "M84 12a2 2 0 1 1 0 4 2 2 0 0 1 0-4z", "rule": "evenodd"},
                    {"d": "m1.5, 2e1c-6 0-8-7-14-7", "stroke": 130, "m": true}
                ]
            }}},
            "imagery": {"titleBacking": "halo", "focus": [0, 100], "range": ["#121212", "#e8e8e8"],
                "treatments": {"parallax": 0, "duotone": 100}}
        });
        for theme in [json!({"preset": "motet", "ornament": "none"}), legacy, authored] {
            let request = save(&theme);
            assert!(request.valid());
            let record = json!({
                "$type": WorldConfig::NSID,
                "profileCid": "bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454",
                "config": request.details.unwrap().config
            });
            validate_record(WorldConfig::NSID, &record, catalog().unwrap(), ValidateFlags::empty()).unwrap();
            let projected: WorldConfig = serde_json::from_value(record).unwrap();
            assert!(projected.config.valid());
            assert_eq!(serde_json::to_value(projected.config.theme).unwrap(), theme);
        }
    }

    fn accepted(advanced: &Value) -> bool {
        let request = save(&json!({"preset": "neon", "advanced": advanced}));
        let accepted = request.valid();
        assert_eq!(accepted, request.details.unwrap().config.unwrap().valid());
        accepted
    }

    // Serde preserves unknown nested keys. Trusting its output could give an author a URL, a second mode or raw CSS.
    #[test]
    fn saved_and_projected_themes_only_accept_the_engine_vocabulary() {
        for advanced in [
            json!({"palette": {"mode": "dark"}}),
            json!({"palette": {"depth": {"light": 3}}}),
            json!({"palette": {"overrides": {"dark": {"accentInk": "#aabbc;"}}}}),
            json!({"palette": {"overrides": {"light": {"dangerInk": "#000000"}}}}),
            json!({"shape": {"profile": "cut;display:none"}}),
            json!({"typography": {"tracking": -41}}),
            json!({"material": {"grain": 5}}),
            json!({"chrome": {"tint": i64::MAX}}),
            json!({"motion": {"character": "url(example)"}}),
            json!({"composition": {"post": "ledger"}}),
            json!({"icons": {"weight": 601}}),
            json!({"imagery": {"art": "https://example.org/a.png"}}),
            json!({"imagery": {"dominant": "data:,x"}}),
            json!({"imagery": {"range": ["#000000"]}}),
            json!({"imagery": {"focus": [0, -1]}}),
            json!({"imagery": {"treatments": {"veil": 101}}}),
        ] {
            assert!(!accepted(&advanced), "{advanced}");
        }
        assert!(!save(&json!({"preset": "motet", "ornament": "none", "advanced": {"ornament": {"level": 1}}})).valid());
    }

    // Checking only the path alphabet misses incomplete commands, huge coordinates and untrusted SVG attributes.
    #[test]
    fn ornament_paths_cannot_escape_their_attribute_or_smuggle_unbounded_geometry() {
        for path in [
            json!({"d": "M0 0' onload='x"}),
            json!({"d": "M0 0\nL0 1"}),
            json!({"d": "M0\u{a0}0"}),
            json!({"d": "M0 0C1 2"}),
            json!({"d": "M0 0,L1 1"}),
            json!({"d": "M0 0Q1e30 0 2 2"}),
            json!({"d": "M0 0h1e9999"}),
            json!({"d": "M0 0A2 2 0 0 2 1 1"}),
            json!({"d": "M0 0L1 1", "fill": "url(#paint)"}),
            json!({"d": "M0 0L1 1", "rule": "evenodd'"}),
            json!({"d": "M0 0L1 1", "stroke": 801}),
        ] {
            assert!(
                !accepted(&json!({"ornament": {"custom": {"corner": {"vb": [2,2], "p": [path]}}}})),
                "{path}"
            );
        }
    }

    // A per-path limit alone would allow an oversized theme split across many valid paths or slots.
    #[test]
    fn artwork_has_a_shared_budget_across_all_three_slots() {
        let d = format!("M0 0{}", "h1".repeat(1998));
        let slot = json!({"vb": [512, 1], "p": [{"d": d}]});
        let mut full = json!({"ornament": {"custom": {"corner": slot, "flank": slot, "motif": slot}}});
        assert!(accepted(&full));
        full["ornament"]["custom"]["flank"]["p"] = json!([{"d": d}, {"d": "M1 1"}]);
        assert!(!accepted(&full));
        for invalid in [
            json!({"vb": [1, 1], "p": [{"d": format!("{d}z")}]}),
            json!({"vb": [1, 1], "p": vec![json!({"d": "M0 0"}); 17]}),
            json!({"vb": [1, 513], "p": [{"d": "M0 0"}]}),
        ] {
            assert!(!accepted(&json!({"ornament": {"custom": {"motif": invalid}}})));
        }
    }
}
