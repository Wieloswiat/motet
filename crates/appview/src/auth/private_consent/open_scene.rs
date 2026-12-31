use std::fmt;

use atproto_oauth::scopes::{RpcAudience, RpcLexicon, Scope};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::Utc;
use uuid::Uuid;

use super::{ConsentError, Intent, OPEN_SCENE, Server, SessionRef, Target, covers, exact_space_read_scope, members};

pub(crate) struct SceneOpenToken {
    bearer: String,
    pub(crate) generation: i64,
}

impl fmt::Debug for SceneOpenToken {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SceneOpenToken").finish_non_exhaustive()
    }
}

impl Server {
    /// A delegate needs no creation receipt and cannot use this permission to set up a World.
    /// The caller checks the Scenes duty before this request and again before releasing the reply.
    pub(crate) async fn delegate_open_consent(
        &self,
        headers: &HeaderMap,
        session: SessionRef,
        actor: &str,
        world: &str,
    ) -> Result<(i64, Option<Response>), ConsentError> {
        let (config, _, current) = self.approved_owner_grant(headers, Some(session)).await?;
        if current.grant.did != actor || !crate::auth::matches_account(headers, actor, true) {
            return Err(ConsentError::Session);
        }
        let space = members(world).ok_or(ConsentError::Unsupported)?;
        let generation = current.generation;
        let target = Target::DelegateOpen(space);
        let requested = target.scope(config, &current.grant.scope);
        if covers(&current.grant, &requested) {
            let space = target.space().ok_or(ConsentError::Unsupported)?;
            if !self.verify_candidate_read(&current.grant, space).await {
                return Err(ConsentError::Unavailable);
            }
            return Ok((generation, None));
        }
        let intent = Intent {
            owner: session,
            attempt: Uuid::new_v4(),
            target,
        };
        let response = self.request_private_consent(current, intent, requested).await?;
        Ok((generation, Some(response)))
    }

    pub(crate) async fn scene_open_grant_current(
        &self,
        headers: &HeaderMap,
        session: SessionRef,
        generation: i64,
    ) -> Result<bool, ConsentError> {
        let (_, _, live) = self.approved_owner_grant(headers, Some(session)).await?;
        Ok(live.generation == generation && live.grant.expires_at > Utc::now().timestamp())
    }

    /// Only the narrower play approval requires a live appointment check.
    /// A legacy opener can have a public profile and no member table. Either
    /// way the tenor must authorize each opening, including exact retries.
    pub(crate) async fn opening_overview_token(
        &self,
        headers: &HeaderMap,
        session: SessionRef,
        actor: &str,
        world: &str,
        generation: Option<i64>,
    ) -> Result<Option<String>, ConsentError> {
        let (_, _, current) = self.approved_owner_grant(headers, Some(session)).await?;
        if current.grant.did != actor || generation.is_some_and(|expected| expected != current.generation) {
            return Err(ConsentError::Session);
        }
        if !current.grant.has_scopes(&super::delegate_open_rpc(world)) {
            return Ok(None);
        }
        let audience = format!("{world}#motet_tenor");
        let method = motet_lexicons::at_motet_pilot_play_memberoverview::NSID;
        crate::auth::require_rpc(&current.grant, actor, &audience, method).map_err(|_| ConsentError::Unsupported)?;
        // Never refresh into a replacement grant after sending an opening.
        let token = self
            .pds
            .service_token_from_grant(&current.grant, &audience, method)
            .await
            .map_err(|_| ConsentError::Unavailable)?;
        if !self
            .scene_open_grant_current(headers, session, current.generation)
            .await?
        {
            return Err(ConsentError::Session);
        }
        Ok(Some(token))
    }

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
        if current.grant.scene_refresh_due() {
            self.refresh_scene_grant(&session).await?;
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
        if !self
            .scene_open_grant_current(headers, session, current.generation)
            .await?
        {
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
        let current = self
            .scene_open_grant_current(headers, session, token.generation)
            .await?;
        Ok(current.then_some(token.bearer))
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
