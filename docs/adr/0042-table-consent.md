# 0042. Let players choose automatic activity, portraits and borrowed roles

Status: Provisional for the January playtest. Supersedes the portrait and
speaker limits in [0036](0036-characters-and-casting.md) and parts of the
activity and character approval rules in [0039](0039-january-tables.md).
Extends [0040](0040-post-changes.md) for posts and edits.

## Checking private activity

A turn reminder can reveal a private World on a shared screen. Check only
on request unless the player opts in for this account on this browser.
Then check on a visible visit to Home or Inbox, not in the background.
The World menu, more pages and member announcements still need a click.

Store only `1` in local storage under a key derived from a hash of the
account DID. This is a pseudonym, not a secret. Someone who knows the DID
can check for it. Warn that the choice survives sign-out. Hiding activity
does not turn it off. Turning it off removes the key. If removal fails,
hide the results and warn that the setting may still be on.

Recheck the choice before automatic requests and before showing results.
If storage is missing, invalid or unreadable, allow only manual checks.
Clear results and ignore late replies on withdrawal, a hidden tab, an
account change, a failed account check or a safety change. Do not restart
that check when the tab returns or another tab opts in.

Show invitations but no scenes to invitees. Check each member’s access
before showing scene codes, shared labels, unread status or their own turn
deadline. Checking neither opens a scene nor marks it read. Keep results out
of browser storage, URLs, public search and [email](0033-inbox-reminders.md).

## Portraits on members-only sheets

A public blob would expose the image. Instead, encrypt one JPEG and its
description with the sheet on the World’s shard. The tenor limits the JPEG
to 96,000 bytes and 512 pixels per side and re-encodes it to strip metadata.
Return it only with an individual sheet to a current member with roster
access. Keep it out of directories, scenes, bylines, repos and Spaces.

Only the author can edit an unarchived World’s sheet. Require the current
revision to replace or explicitly remove a portrait. Omission preserves it
so older editors cannot erase it. **Restore portrait** undoes an unsaved
change. After a lost reply, retry the same operation with the original
bytes. Return the current sheet or an error, never a removed portrait.

Hide the editor and revoke image URLs when the tab hides. Recheck the
account and membership before showing unsaved work kept in memory.
Recover saved portraits with the tenor’s shard and master key. An AppView
rebuild cannot recover them. Logs and backups can retain removed images.

## Lending a character and asking for a roll

In an open scene of an unarchived World, offer two independent choices.
Neither changes the cast, grants access or gives anyone an extra turn.

- **Borrow a character.** With approval enabled, only the World owner can
  lend one of their own approved characters as a non-player character
  (NPC). Allow one borrower per card and one borrowed card per player in
  that scene. A cast member can choose the NPC instead of a regular
  character for an in-character post. The player remains the author.
  The owner can revoke the loan without recasting the scene. Unlike
  ordinary assignments, borrowing requires current approval on every use,
  including edits. Check the exact grant and listed public card CID or
  private sheet revision. Retirement stops borrowing. Reinstatement does
  not revive the grant. Earlier bylines stand.
- **Request a roll.** The owner or a Scenes delegate can ask a cast member
  to roll, replace the request or cancel it. The player can decline, post
  without answering or answer in a post. Matching dice alone do not count.
  Check the request ID, player and dice. Consume the request only with the
  first successful admission, in the same transaction as the roll. Keep the
  original result on edits and retries. This is not a separately signed
  [dice result](0024-durable-dice.md).

Encrypt grants and requests on the tenor. Show them only to the player and
those who can manage them. A Scenes delegate cannot inspect another
player’s grants. Check choices before sending and again at admission.
A public post reveals the choices it uses. Verify them against the original
admission, not today’s controls.

Require the scene CID and controls revision for changes. On a lost reply,
retry with the same operation ID and input and a fresh service token. Check
access again and return current controls. Never restore an old choice.
Recheck the active account and permission before sending and before
releasing data. For private scenes also recheck the selected scene and
reader.
