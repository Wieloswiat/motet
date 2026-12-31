# 0040. Keep a post’s place and show the version a reply answered

Status: Proposed. Extends [0026](0026-request-driven-tenor.md),
[0036](0036-characters-and-casting.md) and [0037](0037-members-only-play.md).

Alice rolls and posts. Bob replies. Alice corrects a sentence. Readers should
see the correction in the same place, the original roll, and a way to read
what Bob answered. An edit must not give Alice another turn or let her move
Bob’s reply to a different conversation.

## Start with public history, without an editor

The tenor already admits public edits. The World gives each version its own
admission. `replaces` names the previous **post CID**, not the previous
admission. A CID identifies bytes, not an event: changing A to B and back to
A gives three admissions but only two post CIDs.

Offer **Earlier versions** on a visible post and **Version replied to** on a
reply. Start at the current admission in that World, scene, epoch and place.
Walk back in World repo order, checking `replaces`, post URI and author at
each step. Use the admission URI and CID to page through distinct decisions.
For a reply, require its exact post URI and CID in the same scene. Do not
pick a place if the target is ambiguous. Never use the latest text as a
substitute. The AppView may never have observed the requested version.

Use a signed-in AppView procedure, `postHistory`. Name the current admission
on screen. Ask for the preceding admission or the version it replies to.
Derive the target on the server. Limit the walk and return one version at a
time, not the whole thread. `actor` and `X-Motet-Account` must match the
active session.

Check the source, the current target and the requested version. Exclude
closed places, withdrawn versions, inactive accounts, labelled records,
blocked or muted authors and filtered text. Recheck the session, safety
settings and public read restriction before release. Missing, ambiguous and
hidden targets all say “Version unavailable”. Show no counts or excerpts.
`getRecordVersion` alone cannot answer this question: even a post the World
never admitted can have an observed version.

Use the archive-derived views for both live reads and rebuilds. Rank
admissions before filtering or fetching bodies. A missing or hidden new
version must not put an old one back on screen. After an observed deletion,
identical bytes alone cannot reconnect history. Require evidence of a new
admission at a new place after the old one closed; otherwise withhold it.

## Editing is a separate action

Only the author can change the prose. Keep the original time, lane,
speaker, reply, mention recipients, labels and attachments. Preserve unknown
fields or refuse the edit. The original post and its first World admission
remain the only source of a roll request and result. An edit carries neither.
Check the original pair before displaying that result, never a result from
another placement. Do not advance a turn or reading position.

New edits name the previous World admission by URI and CID in
`previousAdmission`. Include it on the post, on the new admission and with
`replaces` in `play.submitAdmission`. Check host support before writing.
The tenor reads the new record from the author’s PDS and compares the
unchanged fields. For a public update the client supplies the old record;
the tenor recomputes its CID and checks it against the previous admission.
The shard writer checks that the named admission is still current. Two
edits cannot both replace it, even if the prose changes back. Old records
without this field need no rewrite. Never downgrade a new edit to the old
CID-only request.

- **Public:** Use `editPost` and the existing public outbox. Give the edit a
  new operation ID, not a new record key. Require the reviewed version to
  still be current at the author’s PDS. Use `putRecord` with `swapRecord`;
  never overwrite an unadmitted change. Include edits in the checks that
  stop pending writes before deletion or a World visibility change.
- **Members only:** Do not rely on personal Space updates being conditional.
  Create a post under a fresh author key in the same Space and generation.
  Read back both pins. The tenor must recognize the predecessor even when
  the caller omits it from the request: reject a mismatch, never admit an
  edit as a new post. Order publication by the original post, not the new
  key. Never reuse an earlier key for a new place. Keep this mode off until
  the reader, archive replay and withdrawal checks understand these edits.

Tell the author before sending that earlier versions remain readable and
that the record or image can reach its host even if the World refuses it.
Public copies cannot be recalled. Space readers may see unadmitted material
outside Motet. Neither withdrawal nor losing access erases copies or backups.

Check the selected account, grant, host, posting rights, current speaker,
safety filters and audience before sending, including after a token refresh.
An archived World or closed scene allows reading, not edits. The tenor checks
again at admission. After a lost write reply, read back the exact bytes at
the original host. A miss does not prove failure. Never retry as a create,
change the base version or roll again. Retry admission with the same input
and operation ID and a fresh token. Keep private retries in the original
session, without prose in the retry journal. A receipt is not read access.

## Replies, mentions and images

- A new reply names a visible, current admission’s post in the same scene.
  Keep that pin after an edit. A quotation is a separate copy; say so before
  inserting it. Recheck the target before sending. Revealing muted text for
  reading does not make it quotable.
- A link is not a request to notify someone. Let writers explicitly choose
  players in the cast. Check those DIDs before sending. Count a reply or
  mention only once per recipient and original admission, after checking
  access and safety on both sides. An edit is not a new alert. Private
  activity requires live scene access and never triggers
  [email](0033-inbox-reminders.md).
- Allow up to four JPEGs with descriptions on a new post. Bound the total
  upload and decoded pixels. Strip metadata by re-encoding before upload.
  Store blob references, not remote links. Verify type, size and CID on
  upload and fetch. Serve only re-encoded images from the exact visible
  version. Check descriptions like prose. Check access before fetching an
  image and again before returning it. A missing image leaves the prose
  readable.
  For public posts use the author’s public PDS. For private posts require
  authenticated blob storage in the author’s exact scene Space. Keep private
  uploads disabled until that round trip and access revocation work on the
  hosted PDS. A public blob grant cannot authorize a private upload. Never
  pack a gallery into a size-limited scene snapshot.

For private actions use the selected scene, place and a short-lived opaque
version choice, not a record address from the browser. Refresh authenticated
World and author snapshots even when a write notification was missed. Retain
only exact, still-present admitted versions in the protected archive. Verify
one unbroken chain per place. A closing or observed removal of any link
withholds the whole place, even on replay. Keep the existing read limits and
recheck the heads, generation, reader and session before release.

Keep private content out of public queries, URLs, logs, notifications outside
Motet and browser storage. Use `private, no-store`. On hiding the page,
switching accounts or losing access, clear the view and editor, revoke image
URLs and discard late responses.

## Checks before enabling each step

1. Replay out-of-order public A → B → A admissions, a missing body and an
   unadmitted update. Check Bob’s exact reply before and after rebuild. Race
   a block, withdrawal, identical recreation or public read cutoff with it.
2. Race two editors, removal from the cast and archiving against a write.
   Lose the PDS and admission replies and restart the tenor. Check one place,
   the same dice, no second turn and no duplicate alert. A pasted link must
   not notify anyone. Reject a substituted blob or a misleading MIME type;
   check that uploaded JPEGs contain no location metadata.
3. Drop a private notification. Try the same CID in another Space, fork the
   edit chain, remove an old key and revoke a reader during image delivery.
   Check the real PDS, protected replay and two browser accounts. Neither
   denied bytes nor a partial page should reach the reader.
