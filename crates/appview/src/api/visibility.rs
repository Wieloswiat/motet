//! Do not hold a connection during XRPC dispatch: the handler may need
//! another one or wait on a remote host. Recheck at release, ordering the
//! decision with the transaction that first hides a World's public history.

use axum::extract::{Path, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use motet_xrpc::XrpcError;
use sqlx::{PgConnection, PgPool};

pub(crate) async fn lock_public_reads(connection: &mut PgConnection) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT epoch FROM service.public_read_epoch FOR SHARE")
        .fetch_one(connection)
        .await
}

// These handlers release replies themselves, under a specific World grant,
// a private consent, or a transaction that already holds the cutoff.
// A second wait here could outlive those checks even on rollback.
fn independent(method: &str) -> bool {
    use crate::private_spaces::{continuation_wire, entry, read_wire};

    crate::inbox::is_method(method)
        || crate::moderation::is_method(method)
        || entry::is_method(method)
        || read_wire::is_method(method)
        || continuation_wire::is_method(method)
        || crate::writes::members_post::is_method(method)
        || matches!(
            method,
            motet_lexicons::at_motet_pilot_convertworld::NSID
                | motet_lexicons::at_motet_pilot_auth_getsession::NSID
                | motet_lexicons::at_motet_pilot_posthistory::NSID
                | motet_lexicons::at_motet_pilot_getpostimage::NSID
                | motet_lexicons::at_motet_pilot_memberactivity::NSID
                | motet_lexicons::at_motet_pilot_memberhistory::NSID
                | motet_lexicons::at_motet_pilot_membercharacters::NSID
                | motet_lexicons::at_motet_pilot_membersceneedit::NSID
                | motet_lexicons::at_motet_pilot_memberoverview::NSID
                | motet_lexicons::at_motet_pilot_memberlore::NSID
                | motet_lexicons::at_motet_pilot_memberaway::NSID
                | motet_lexicons::at_motet_pilot_memberturn::NSID
                | motet_lexicons::at_motet_pilot_openmembersscene::NSID
                | motet_lexicons::at_motet_pilot_playernotes::NSID
                | motet_lexicons::at_motet_pilot_campaign::NSID
                | motet_lexicons::at_motet_pilot_createpost::NSID
                | motet_lexicons::at_motet_pilot_editpost::NSID
                | motet_lexicons::at_motet_pilot_getscenecontrols::NSID
                | motet_lexicons::at_motet_pilot_beginworld::NSID
                | motet_lexicons::at_motet_pilot_finishworld::NSID
                | motet_lexicons::at_motet_pilot_openscene::NSID
                | motet_lexicons::at_motet_pilot_closescene::NSID
                | motet_lexicons::at_motet_pilot_setscenecast::NSID
                | motet_lexicons::at_motet_pilot_membership::NSID
                | motet_lexicons::at_motet_pilot_listactivity::NSID
                | motet_lexicons::at_motet_pilot_listmemberworlds::NSID
                | motet_lexicons::at_motet_pilot_rosterconsent::NSID
                | motet_lexicons::at_motet_pilot_manageworld::NSID
                | motet_lexicons::at_motet_pilot_deleteworld::NSID
                | motet_lexicons::at_motet_pilot_applications::NSID
                | motet_lexicons::at_motet_pilot_themehistory::NSID
                | motet_lexicons::at_motet_pilot_sceneturn::NSID
                | motet_lexicons::at_motet_pilot_away::NSID
                | motet_lexicons::at_motet_pilot_scenetools::NSID
                | motet_lexicons::at_motet_pilot_editlore::NSID
                | motet_lexicons::at_motet_pilot_managecharacter::NSID
                | motet_lexicons::at_motet_pilot_worldmoderation::NSID
                | motet_lexicons::at_motet_pilot_gmroles::NSID
                | motet_lexicons::at_motet_pilot_characterreview::NSID
        )
}

pub(super) async fn fence(
    State(pool): State<PgPool>,
    Path(method): Path<String>,
    request: Request,
    next: Next,
) -> Response {
    if request.method() == axum::http::Method::OPTIONS || independent(&method) {
        return next.run(request).await;
    }
    let Ok(epoch) = sqlx::query_scalar::<_, i64>("SELECT epoch FROM service.public_read_epoch")
        .fetch_one(&pool)
        .await
    else {
        return XrpcError::Internal.into_response();
    };
    let read = request.method() == axum::http::Method::GET;
    let browser = crate::auth::browser_binding(request.headers());
    let response = next.run(request).await;
    // In particular, keep an access denial: the reader must conceal the
    // previous page rather than treating a revoked grant as an outage.
    if !response.status().is_success() {
        return response;
    }
    let release = async {
        let mut tx = pool.begin().await.map_err(|_| XrpcError::Internal)?;
        if lock_public_reads(&mut tx).await.map_err(|_| XrpcError::Internal)? != epoch {
            return Err(XrpcError::NotFound);
        }
        if let Some(binding) = browser {
            binding.check(&mut tx).await?;
        }
        tx.commit().await.map_err(|_| XrpcError::Internal)
    };
    match release.await {
        Ok(()) => return response,
        Err(error) if read => return error.into_response(),
        Err(_) => (),
    }
    // A write might already have committed. Keep its exact retry rather
    // than returning a refusal which implies it is safe to start over.
    XrpcError::Protocol {
        status: axum::http::StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "visibility changed during the request".into(),
    }
    .into_response()
}
