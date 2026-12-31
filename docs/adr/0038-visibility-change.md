# 0038. Make a public World members-only without rewriting its history

Status: Proposed. Extends [0031](0031-world-settings-and-applications.md)
and [0037](0037-members-only-play.md) for Worlds hosted by Motet.

Only the owner can make this change. It keeps the World’s identity and
membership. It is permanent, unlike archiving. Before asking the owner to
confirm, say:

> Anyone can still download records you and your players have already made
> public from ATProto endpoints, including those Motet operates. Copies
> cannot be recalled. Public posts already sent may still appear.

## What players can read

Keep the original public records and signed history. Do not filter public
repo exports. On Motet, hide the old scenes and posts from public pages,
search, notifications and exact version lookups. Keep this restriction in
AppView service state so rebuilding the index cannot undo it.

Offer the old scenes separately as read-only history. Require current
membership and access to the members Space each time, including before
returning text. Show only admitted versions. Continue to honor withdrawals,
closings and safety filters. Recreating the same text after deletion must
not bring back the old post.

Start new scenes in new private Spaces. Never copy old drafts, casts or
posting permissions into them. Leave the old public profile and settings
unchanged. Keep later edits private and admit new members by invitation.
Do not expose earlier roster records, applications or character drafts to
a wider audience.

## When to confirm the change

Before starting, check that the World and its members can use private play.
Stop new public sends and freeze public scene changes on the tenor. A send
with an unknown outcome may be checked but not sent again. Publish earlier
admissions and closings to their original destinations. Until they finish,
the old scenes are still public.

Check the AppView’s history against the final public records. Stop public
reads before enabling private play. Confirm success only when the tenor
and AppView agree on the change and members can read the old scenes.
If a reply is lost, check the owner’s authority again and resume the same
operation. Never reopen public access to recover from a failure.
