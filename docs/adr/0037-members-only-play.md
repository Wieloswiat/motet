# 0037. Keep members-only play out of public records

Status: Accepted. Extends [0031](0031-world-settings-and-applications.md)
and [0036](0036-characters-and-casting.md) for hosted Worlds.
[0022](0022-private-space-ingestion.md) remains a proposal.

## What members can see

Players need the rules and content limits before reading a scene. Show all
current members the World’s name, description, language, genre, tags, game
system, pace, post length, rules, content limits and theme. This includes
existing settings and future edits. An invitation alone is not membership.

Return only the player-facing fields, not the owner’s settings form. Keep
that check on the tenor so members need no access to the GM Space. Adding a
new setting must not automatically expose it to members.

Let any current member with roster access read the World’s Lore and request
Away notes. Only the owner edits Lore. A scene gets a separate directory
label only if the opener supplies one. Never infer it from the title.
Listing a scene does not authorize reading it. Check the selected scene
before showing posts, turns or reading progress. Only the cast can post.

## Where the data lives

Keep posts and admissions in the scene Space. Keep Lore on the tenor’s
World shard, like members-only character sheets. Public page records would
expose the text, and sharing the GM Space would expose unrelated records.
The shard writer can check membership, the owner’s grants, versions and
links in the same transaction. Encrypt pages, their index and retry receipts.
Audit the edit without naming the page. There is no public history or
portable Lore record.

Save the cast order and pace with the private scene. Encrypt its turn queue
and keep it out of public activity. An admission and its turn change must
commit together. Away notes belong to the World, not an individual scene.

## Resuming on another device

Public bookmarks and drafts stay in the browser. For members-only scenes,
let players save their place and their writing independently. Keep both in
encrypted AppView service storage, not a browser store or a Space readable
by other members. Bind each to the player’s account, Space and generation.
A new device must still obtain access to the scene.

Keep only the furthest place the reader explicitly marks. Reading must not
advance it. This lets a player resume without keeping a reading log or
telling the World how far they read.

Keep one optional draft of the exact prose, not a post or a pending send.
Require posting consent and recheck scene access for every draft action.
Never save or load automatically. Ask before replacing text in the editor
or on the server. To avoid losing work from another device, require the
current draft revision to replace or delete it. Posting leaves the saved
draft intact.

The hosts process the text. This is not end-to-end encryption. Storage keys
can reveal identifiers. The World’s log can retain earlier versions and
backups can retain deleted drafts. Removing a member or deleting a page
cannot recall copies.
