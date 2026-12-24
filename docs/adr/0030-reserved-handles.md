# 0030. Keep reserved player handles off limits after signup

Status: Accepted. Extends the local PDS patch policy in
[0017](0017-rust-pds-local-network.md) and [0029](0029-player-portal.md).

An operator may reserve an old name before moving an account. Players who
remember the name should not mistake a new holder for the original account.

The pinned PDS checks its handle denylist at signup and when refreshing an
identity. Apply the same check to the normalized target of a rename, before
submitting any change to the PLC directory. A failed lookup stops the change.
An operator who wants to reassign a reserved name must explicitly release it
first. Reserving a name does not rename its current holder.

Keep the check in the PDS, not in the web form. Clients can request a rename
directly. Do not change the hosted suffix, ownership proof for external names,
or the DID-based permissions in Motet. Remove the patch when the upstream PDS
passes both checks in `network-smoke` without it.
