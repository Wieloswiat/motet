# 0043. Move public scenes, return to private play and report accounts

Status: Provisional for the January playtest. Extends
[0039](0039-january-tables.md) and [0042](0042-table-consent.md).

## Moving a public scene

Moving a scene changes where players find it, not its identity or audience.
Let anyone who can edit the cast of an open public scene change its location
or story arc in the same edit. Require the current scene CID and a tenor
that supports moves. An older host could apply the cast change alone.

The tenor checks new destinations against the World’s active locations and
arcs. An omitted field keeps its value, even if archived. An empty string
clears it. Archiving the World stops new moves. An authorized exact retry
returns the original receipt without moving the scene again.

If the cast and roles stay the same, keep character loans and roll requests
without renewing anyone’s permissions. Otherwise cancel them. Advance the
controls revision even on a move back: the scene can have its old CID again.

## Returning from private activity

Let players choose a scene directly from activity, even without a shared
label. Pass the choice once, in memory, to `/play/continue`. Never put it in
the URL, browser history or storage. Discard it on expiry, a hidden tab or
an account change. Never replace a pending scene request.

Before and after reserving the choice, the AppView checks the session and
asks the tenor for the same page. Confirm that the player can still read
the selected scene. A new post need not invalidate the choice. A changed
label or a recreated scene must. Choosing a scene neither grants access
nor advances the saved place. Ask separately for permission to read it.

## Reporting a player from a private scene

Motet moderators need not be scene readers. Offer **Report account** for
the post’s author, not the owner of a borrowed character. Ask before sending
the reporter’s and author’s account IDs, a reason and an optional note to
Motet moderation. Attach no post, scene or World details. Send no copy to
the World. Warn against pasting private text: deleting the post or World
does not delete the report.

## Entering dice

A post can specify one group of like dice and one modifier. Show `d6 + d6 - 1`
as `2d6-1` before applying it. Reject `d6 + d8` rather than change the odds.
Send the numbers, not the expression. The tenor rolls on admission. This is
not a separately [signed result](0024-durable-dice.md).
