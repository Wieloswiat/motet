# 0034. Delete Worlds from their host

Status: Accepted. Extends [0014](0014-tenor-state-in-slatedb.md) and
[0031](0031-world-settings-and-applications.md).

Archiving keeps a World readable. Owners also need to remove a World, and an
operator needs to remove one whose owner is gone or whose settings no longer
load.

## Who may delete

The tenor accepts `at.motet.pilot.play.deleteWorld` from the World's recorded
owner, or from an account in `MOTET_ADMIN_DIDS`. Roles and grants don't count:
they can be the part that broke. An owner may still delete a private World
after losing their hosted account.

There is no undo. The web app asks for the World's name first.

## What happens

One shard operation removes the World's identity, keys, repo head, Space
inventory, queued work and rules. Every other method then refuses the World.
The operation also emits an `#account` event with the status `deleted`.
Relays and AppViews hide the account when they receive it, so Motet needs no
second list of deleted Worlds.

A background job removes the remaining rows in small batches. It continues
after a restart. It replaces the World's stored firehose events with the
account status, because a gap would look like lost history to a consumer.

The tenor keeps a tombstone with the owner's DID and the time. It lets a lost
reply be retried and reserves the World's address for the same owner. Someone
else must not receive visitors who follow an old link.

## What stays

- Posts, public character cards and profiles belong to their authors' repos.
- The World's `did:plc` belongs to its owner, who holds the first rotation key.
- Issued Space credentials name members until they expire. They stop working
  at once.
- Earlier shard log segments, the AppView's archives and backups keep old
  copies. They are not served. Removing them needs log compaction and the
  erasure records described in [0022](0022-private-space-ingestion.md).
- Copies made by other services. Those services should honor the account
  status, but Motet cannot make them.

Don't describe deletion as complete erasure until the log and archive copies
are removed too.

## Consequences

A log segment that ends a World uses format 3. An older tenor refuses to
replay it, so roll back only after a checkpoint, about ten seconds later.

A new key family that stores World data must be added to `keys::world_rows`.
The deletion test scans the whole shard and fails if anything is left.
