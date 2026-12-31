# 0041. Ask to open scenes in one World at a time

Status: Provisional for the January playtest. Extends the PDS patch policy
in [0017](0017-rust-pds-local-network.md) and [0029](0029-player-portal.md).

A [Scenes delegate](0039-january-tables.md) needs permission to open a
members-only scene in one World. Motet cannot list every future World in
its public OAuth client metadata. It declares
`rpc:at.motet.pilot.play.openMembersScene?aud=*` but asks the player to
approve that method for the selected World’s tenor. The pinned Rust PDS
compares these strings literally and rejects the narrower request.

Patch only the PDS check against published metadata. For `motet.at` and
`motet.test`, require the private consent callback and an explicit consent
prompt. Under that exact declaration, accept one `openMembersScene` request
for a PLC DID followed by `%23motet_tenor`. Require a read of that same
World’s roster as the only Space permission. Check it and every other
permission as before. Omit Motet scopes from reports of a failed comparison:
they can identify private Worlds and scenes.

Never replace the requested audience with `*`. The AppView still requires
the exact returned permissions. The tenor still checks the player’s duties.

Remove `player-scene-consent.patch` when an upstream PDS passes the narrow
and reverse cases in the patch and the delegate journey in
`member-duties.e2e.ts` without it. Check that refusals still omit private
identifiers before removing the change to logging.
