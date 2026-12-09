use std::fmt;

use atproto_oauth::scopes::{RpcAudience, RpcLexicon, Scope};
use axum::http::HeaderMap;
use chrono::Utc;

use super::{ConsentError, OPEN_SCENE, Server, SessionRef, covers, exact_space_read_scope, members};
use crate::auth::pds::{PdsError, REFRESH_MARGIN_SECS};

pub(crate) struct SceneOpenToken {
    bearer: String,
    generation: i64,
}

impl fmt::Debug for SceneOpenToken {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SceneOpenToken").finish_non_exhaustive()
    }
}

impl Server {
    /// A current provider grant may authorize dispatch, not the World role.
    /// The tenor still verifies the exact service JWT and the actor's current role.
    pub(crate) async fn private_scene_open_token(
        &self,
        headers: &HeaderMap,
        session: SessionRef,
        actor: &str,
        world: &str,
    ) -> Result<Option<SceneOpenToken>, ConsentError> {
        let (_, _, mut current) = self.approved_owner_grant(headers, Some(session)).await?;
        if current.grant.did != actor {
            return Err(ConsentError::Session);
        }
        if current.grant.expires_at <= Utc::now().timestamp().saturating_add(REFRESH_MARGIN_SECS) {
            self.pds.fresh_grant(&session).await.map_err(|error| match error {
                PdsError::Session => ConsentError::Session,
                _ => ConsentError::Unavailable,
            })?;
            (_, _, current) = self.approved_owner_grant(headers, Some(session)).await?;
        }
        let audience = format!("{world}#motet_tenor");
        let space = members(world).ok_or(ConsentError::Unsupported)?;
        if current.grant.did != actor
            || !covers(&current.grant, &exact_space_read_scope(&space))
            || !explicit_open_scope(&current.grant.scope, &audience)
            || !self.verify_candidate_read(&current.grant, &space).await
        {
            return Ok(None);
        }
        let (_, _, live) = self.approved_owner_grant(headers, Some(session)).await?;
        if live.generation != current.generation {
            return Ok(None);
        }
        let token = self
            .pds
            .service_token_from_grant(&current.grant, &audience, OPEN_SCENE)
            .await
            .map_err(|_| ConsentError::Unavailable)?;
        Ok(Some(SceneOpenToken {
            bearer: token,
            generation: current.generation,
        }))
    }

    /// Check the same grant after the journal commit, immediately before sending.
    pub(crate) async fn release_scene_open_token(
        &self,
        headers: &HeaderMap,
        session: SessionRef,
        token: SceneOpenToken,
    ) -> Result<Option<String>, ConsentError> {
        let (_, _, live) = self.approved_owner_grant(headers, Some(session)).await?;
        Ok((live.generation == token.generation).then_some(token.bearer))
    }
}

fn explicit_open_scope(scope: &str, audience: &str) -> bool {
    // Legacy generic scope is not private scene consent, even if a PDS
    // offers a service JWT under that scope.
    let method = RpcLexicon::Nsid(OPEN_SCENE.into());
    let target = RpcAudience::Did(audience.into());
    scope.split_ascii_whitespace().any(|scope| {
        matches!(Scope::parse(scope), Ok(Scope::Rpc(granted))
        if granted.lxm.contains(&method) && (granted.aud.contains(&target) || granted.aud.contains(&RpcAudience::All)))
    })
}

#[cfg(test)]
mod tests {
    use super::{OPEN_SCENE, explicit_open_scope};

    #[test]
    fn legacy_scope_cannot_authorize_private_open_but_a_current_exact_scope_can() {
        let world = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#motet_tenor";
        assert!(!explicit_open_scope("atproto transition:generic", world));
        assert!(!explicit_open_scope("atproto rpc:*?aud=*", world));
        let exact = format!("rpc:{OPEN_SCENE}?aud={}", world.replace('#', "%23"));
        assert!(explicit_open_scope(&exact, world));
        assert!(!explicit_open_scope(
            &exact,
            "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb#motet_tenor"
        ));
    }
}
