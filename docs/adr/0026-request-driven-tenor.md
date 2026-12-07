# 0026. Drive the tenor from client requests and Space notifications without Tap

Status: Accepted. Amends the tenor public-sync assumptions in
[the backend plan](../plan.md).

## Context

The backend plan assumed every tenor would run its own Indigo `tap` consumer
alongside the AppView, so public posts written by independent clients without
an admission call and public post deletions would reach the tenor from the
relay firehose.

Running `tap` requires a separate Go service, relay crawl/backfill traffic, and
a SQLite or PostgreSQL database. That contradicts the tenor's self-hosting
design: one `motet-tenor` binary, one master key file, and one S3-compatible
bucket ([0006](0006-storage.md), [0014](0014-tenor-state-in-slatedb.md)).
`crates/tenor` never implemented a Tap client, leaving `MOTET_TAP_URL` on the
compose `tenor` service unused.

## Decision

Keep `motet-tenor` purely request- and Space-notification-driven. Do not run or
embed Tap in the tenor.

- **Post admissions:** Both the AppView outbox and independent clients submit
  posts for admission by calling `at.motet.pilot.play.submitAdmission` on the
  World's tenor with a single-use member service token
  ([0018](0018-world-service-auth.md), [0021](0021-single-use-member-tokens.md)).
  Calling `submitAdmission` is part of the published client contract for
  posting to a World, not an AppView-only shortcut. The tenor still fetches and
  verifies the pinned `(uri, cid)` from the author's PDS or Space repo before
  committing the admission.
- **Private Spaces:** Spaces have no relay or Tap stream. As Space host and
  authority, the tenor receives Space commits directly or through
  `com.atproto.space.notifyWrite`, backed by bounded Space repo reconciliation
  ([0022](0022-private-space-ingestion.md)) when notifications are delayed or
  dropped.
- **Public post deletions:** Only the AppView runs Tap for public repository
  sync. When an author deletes a public post on their PDS, Tap delivers
  `Action::Delete` to the AppView, clearing the live record pointer in the
  archive and `projection.records`. Consistent with `rules::view::WorldView`,
  the AppView hides an author-deleted public post as soon as Tap delivers the
  repo deletion (showing a tombstone unless a World's disclosed retention
  policy keeps a World-authored copy), without requiring every self-hosted
  tenor to run Tap and a database. When the tenor learns of a deletion —
  through an explicit closing call, read-back check, or Space reconciliation —
  it still publishes `at.motet.pilot.closing` so a later byte-identical
  recreation cannot reuse the closed admission's place.

## Consequences

Self-hosting a tenor stays one Rust binary plus one S3-compatible bucket, with
no Go sidecar or SQL database.

An independent client that writes a public `at.motet.pilot.post` record to its
PDS without calling `play.submitAdmission` leaves that record in the author's
repository outside the World until a client submits it for admission.

In `crates/appview/src/projection/schema.sql`, the `posts` view currently joins
`record_versions` without requiring `records.cid IS NOT NULL`, so public scene
queries still wait for `at.motet.pilot.closing` today; filtering unclosed
repo-deleted posts in `projection` remains to be wired alongside post-deletion
UI.
