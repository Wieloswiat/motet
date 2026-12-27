//! A roster page identifies possible consent targets. It never authorizes a scene read.

use std::fmt::Write as _;

use atproto_identity::resolve::{InputType, parse_input};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use motet_lexicons::at_motet_pilot_memberscenedirectory::DirectoryEntry;
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use super::{
    Client, Cursor, MEMBERS_SCENE, MemberCredential, ReadConsent, RosterError, SessionRef, bounded, pds_error,
};
use crate::auth::store::SessionStore;
use crate::private_spaces::credential::{SceneSelection, known_space, scene::select_hint};

pub(in crate::private_spaces) struct Directory<'a> {
    pub session: &'a SessionRef,
    pub actor: &'a str,
    pub world: &'a str,
    pub store: &'a SessionStore,
}

pub(in crate::private_spaces) enum ResultPage {
    Listed(Page),
    Selected(SceneSelection),
}

#[derive(Serialize)]
pub(in crate::private_spaces) struct Page {
    pub choices: Vec<DirectoryEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl Directory<'_> {
    pub(in crate::private_spaces) async fn read(
        &self,
        client: &Client<'_>,
        cursor: Option<&str>,
        choice: Option<&str>,
    ) -> Result<ResultPage, RosterError> {
        if !matches!(parse_input(self.world), Ok(InputType::Plc(did)) if did == self.world) {
            return Err(RosterError::Refused);
        }
        bounded(async {
            let credential = client
                .roster_credential(self.session, self.world, ReadConsent::ExactReader)
                .await?;
            self.with_credential(client, &credential, cursor, choice).await
        })
        .await
    }

    pub(in crate::private_spaces::credential) async fn with_credential(
        &self,
        client: &Client<'_>,
        credential: &MemberCredential,
        cursor: Option<&str>,
        choice: Option<&str>,
    ) -> Result<ResultPage, RosterError> {
        if credential.member != self.actor || credential.space.space_did != self.world {
            return Err(RosterError::Refused);
        }
        let scope: [u8; 32] = Sha256::new_with_prefix(b"motet/member-directory/v1\0")
            .chain_update(self.session.as_bytes())
            .chain_update(self.actor)
            .chain_update([0])
            .chain_update(self.world)
            .finalize()
            .into();
        let after: Option<Cursor> = cursor
            .map(|token| {
                let bytes = URL_SAFE_NO_PAD.decode(token).map_err(|_| RosterError::Refused)?;
                self.store
                    .open_directory(&scope, bytes)
                    .map_err(|_| RosterError::Refused)
            })
            .transpose()?;
        let page = client
            .read_roster_page(self.session, credential, after.as_ref())
            .await?;
        if !client
            .pds
            .exact_reader_grant_is_current(self.session, self.actor, &credential.space, credential.grant_generation)
            .await
            .map_err(|error| pds_error("recheck_reader", &error))?
        {
            return Err(RosterError::Refused);
        }
        let identify = |key: &str| {
            let digest = Sha256::new_with_prefix(scope)
                .chain_update(page.fingerprint)
                .chain_update(key)
                .finalize();
            let mut choice = String::with_capacity(64);
            for byte in digest {
                write!(choice, "{byte:02x}").expect("writing to a string cannot fail");
            }
            choice
        };
        if let Some(requested) = choice {
            let (key, _) = page
                .hints
                .iter()
                .find(|(key, _)| identify(key) == requested)
                .ok_or(RosterError::Refused)?;
            let uri = format!("at:space/{}/{MEMBERS_SCENE}/{key}", self.world);
            let space = known_space(self.world, &uri).map_err(|_| RosterError::Refused)?;
            let selection = select_hint(*self.session, space, &page.into_scenes()).map_err(|_| RosterError::Refused)?;
            return Ok(ResultPage::Selected(selection));
        }
        let cursor = page
            .next
            .map(|next| {
                self.store
                    .seal_directory(&scope, &next)
                    .map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
                    .map_err(|_| RosterError::failed("directory_cursor", "seal_failed"))
            })
            .transpose()?;
        let choices = page
            .hints
            .into_iter()
            .map(|(key, label)| DirectoryEntry {
                choice: identify(&key),
                code: display_code(&scope, &key),
                label,
                extra: serde_json::Map::new(),
            })
            .collect();
        Ok(ResultPage::Listed(Page { choices, cursor }))
    }
}

// A new scene changes the page fingerprint, but not how this visitor recognizes
// a previously listed scene. Never use the short code to select a target.
fn display_code(scope: &[u8; 32], key: &str) -> String {
    let digest = Sha256::new_with_prefix(scope).chain_update(key).finalize();
    let mut code = String::with_capacity(10);
    for byte in digest.iter().take(5) {
        write!(code, "{byte:02X}").expect("writing to a string cannot fail");
    }
    code
}
