# 0028. Read public Atmosphere Groups metadata without changing hosted Worlds

Status: Accepted for public reads. Extends [0015](0015-opensocial-group.md);
leaves [0018](0018-world-service-auth.md) in force for hosted Worlds.

## Context

The [Spaces public beta](https://atproto.com/blog/the-spaces-public-beta-is-now-live)
lets people use existing accounts on Spaces-capable PDSes. Spaces is the
transport. [Atmosphere Groups](https://www.atmospheregroups.org/spec/) is a
separate convention for what a group publishes and how its host authorizes
members. The [October introduction](https://atproto.com/blog/atmospheric-groups-intro)
describes an earlier convention, `group.opensocial`, still used by the tenor.
The [December 1 spec](https://tangled.org/atmospheregroups.org/spec/commit/6bb0f3a81381722e627432a0d3473cc12e31f0a1)
uses `org.atgrp`. The two are not aliases.

## Decision

Keep both sets of lexicons. Read beta group metadata for Worlds that already
have a public Motet scene or a legacy World declaration. A photo club's empty
`org.atgrp.declaration/self` does not by itself make it a Motet World.

For a beta declaration, derive `org.atgrp.meta/self` from the declaring DID.
Use an anonymous, key-bound credential to read the **group's own**
`com.atproto.space.policy/self` and `org.atgrp.about/self` from that Space.
Publish the current profile only when the policy is `org.atgrp.policy` with
`publicRead: true`. Verify the reads and check that the commit did not change
between them. Do not fetch private history, follow a pointer in a declaration,
or use a member's credential to fill public pages.

Prefer the beta declaration when a World publishes both. Do not fall back
to the old name because a beta read failed. A verified switch to private
hides the public snapshot; an unreachable host or a refused credential is
not a verified deletion. A previously public name can remain cached until
a new public snapshot or a declaration change. An inactive account status
from Tap stops polling and removes the World from lookup, including after
rebuild. Hiding a World is not erasure of archived public data.

## What still needs a migration

Do not publish beta declarations, mirror policies or reinterpret existing
role grants on hosted Worlds. New Space types mean **different Space URIs**,
with different records, CIDs, writer sets and credentials. Before switching:

- Keep the World DID and its rotation keys. Create the beta meta and members
  Spaces, write `about` and `config`, move member-only rules, and translate
  roles, membership and `canAssign` explicitly. A member must publish their
  own `confirmation`; the tenor cannot write one on their behalf. Do not copy
  private records to the public repo or rewrite archived records under new CIDs.
- Implement the standard Space management methods and `org.atgrp.policy`.
  The host maintains the modality index, leaves unlisted Spaces out, and
  removes writers when they lose write access. Keep GM notes, individual
  casts and applications in separate Spaces: a credential reads a whole Space.
- Decide whether to supersede ADR 0018. Generic beta clients expect a group
  OAuth session with permissions limited by the acting member's current roles.
  Keep member attribution, revocation and the last admin through migration.
  Exercise join, leave, moderation and recovery from an independent client
  before advertising a conforming group host.

Private AppView sync is a separate release decision. A member may sponsor
sync from writers' PDSes; their credential is not a read grant for other
players. The per-reader checks, erasure and recovery gates in
[0022](0022-private-space-ingestion.md) still apply. Spaces is not end-to-end
encryption. Neither a beta SDK test nor the upstream launch clears those gates.
