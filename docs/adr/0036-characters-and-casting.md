# 0036. Keep character drafts, listings and scene roles separate

Status: Accepted. Amends answer retention in [0031](0031-world-settings-and-applications.md)
and retries in [0021](0021-single-use-member-tokens.md).

An applicant may want to reuse a backstory but keep their contact details
private. Accepting a player grants membership. It does not publish a card,
list a character or add anyone to a scene.

## From application to draft

The World owner can edit and preview a template for new characters. Omit
`sheetFields` for the classic sheet. A list of up to twelve fields replaces
it. An empty list leaves the name, summary and optional public portrait.
Each custom sheet keeps its original fields so later template edits cannot
change the meaning of an answer.

In public Worlds the owner can map questions to the summary or custom
fields. Require one-to-one mappings that fit every permitted answer. Never
infer a mapping from matching IDs. Copy the name, never the posting pace.
Omitting `sheetMappings` also copies `pitch` to the summary unless it is a
choice question. An empty list copies only the name.

Show applicants what will be copied. On each submission they choose separately
whether to keep a draft and whether to share the application with appointed
reviewers ([0032](0032-application-reviewers.md)). By default only the owner
can review it and there is no draft. Approval requires the exact submission
under matching terms, including the template and mappings.

With consent, the tenor saves the draft with the encrypted submission. A
request for changes, withdrawal or refusal drops the draft. Acceptance drops
the application questions and answers but keeps the agreed copy. Only the
accepted applicant can retrieve it, through their own application status.
They can discard that version even while the World is archived. Changing
roles preserves the draft while membership continues. Leaving or being
removed clears it. Rejoining does not restore it.

## Public cards

The player reviews the draft and completes required fields before choosing
to publish. At that point the browser reserves a new card key on the
accepted draft. The tenor accepts one key per draft version. Other tabs
must use the same key, even if the first tab closed without a receipt.
This key is independent of the private application version. Reserving it
neither publishes a card nor confirms that a card exists.

The web app publishes to the player's repo, lists the card in the World,
then discards the draft. If listing fails, the card is already public.
Retry the listing, not publication. After a lost publication receipt, only
an exact record match counts as success. Never overwrite another card.

Members can list their own cards before playing. The World publishes
`at.motet.pilot.worldCharacter` with the author and record key, not a copy.
One card can serve several Worlds with different templates. A listing is
not approval or proof of membership. Departure leaves it in place. The
author or World owner can remove it by CID even while the World is archived.
Unlisting does not hide appearances in admitted public posts. The directory
shows both listed and played characters with a current, visible card.

## Members-only characters

Hiding a link cannot make a public card private. The tenor encrypts sheets,
the name index and retry receipts on the World's shard, outside repos,
Spaces and the GM audit. The directory returns names, authors, IDs and
revisions. Members request individual sheets separately. These cards have
no portraits.

Require current membership and read access to the members Space, even for
retries. New sheets must match the current template. Only authors can edit.
Authors and the World owner can delete. Both actions require the current
revision. On departure, hide the cards and refuse new assignments. Keep the
cards for a possible return unless the owner deletes them.

The AppView and tenor process the text. Logs and backups can retain earlier
copies. Deletion is not erasure ([0034](0034-deleting-worlds.md)).

## Who can speak

The cast lists players. A character grants no posting rights or extra turns.
For an in-character post, players must choose one of their assigned
characters. Players without assignments can narrate or, in public scenes,
use any of their own cards. Out-of-character posts name only the player.

Public scenes use card URIs. The author's DID must be in the cast. Bylines
can link to the current card, not a historical copy. Cast edits require the
current scene CID. Omitting `characters` keeps assignments for remaining
players so an older client cannot clear them by accident. An empty list
clears them.

In members-only scenes, assign characters only at opening. Check that the
opener can still read the character directory. Reject stale revisions and
authors outside the cast. Copy the ID, author and name into
the private scene, not the sheet. Renaming or deleting the card or leaving
the World does not rewrite those bylines.

Older tenors can ignore new fields. Before sending assignments the AppView
checks the host for `characterCast` (public) or `memberCharacterCast`
(private). Neither grants permission.

The AppView checks the speaker before sending a post. The tenor checks
again at admission. If a cast change rules out the speaker during a public
write, check the player's repo rather than sending again. A later cast
change cannot reverse an admission or refusal.

## Accounts and retries

For applications, listing changes and private cards, the AppView checks
`actor` and `X-Motet-Account` against the active browser account. For private
cards it uses only the configured tenor and rechecks the session and grant
before returning data.

The tenor identifies the caller by the service token
([0018](0018-world-service-auth.md)). Even reading a private sheet consumes it.
Retry with a fresh token and unchanged operation ID and input. Recheck
access and return current data or an error, never a discarded draft or
superseded sheet. An authorized retry of a completed scene opening returns
the original receipt, not a new scene.
