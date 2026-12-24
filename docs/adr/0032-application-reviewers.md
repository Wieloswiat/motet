# 0032. Let applicants share a submission with appointed reviewers

Status: Accepted. Supersedes the owner-only review rule in
[0031](0031-world-settings-and-applications.md). Its other decisions stand.

The owner of a public World may need help deciding who can join. Giving all
GMs access would expose answers that players sent to the owner alone. Instead,
the owner appoints reviewers and each applicant decides whether to share.

## Who can review

Only the owner can appoint reviewers or revoke their access. Each appointment
names an ordinary member, identifies their current membership record and has
its own version. Reviewers can list shared applications, request changes,
decline or approve. They gain no GM role, roster access or other permissions.
The tenor still checks the owner's current grants and the usual conditions
for approval, including the terms, submission version and available seats.

Without explicit consent, only the owner may review an application. This
includes applications sent before reviewers existed. On each submission,
the applicant can opt in to review by all current reviewers. The applicant
gets a revision of the list, not the reviewers' names or DIDs. If the list
has changed, reject the stale choice. For a shared submission, keep each
reviewer's DID and appointment version with the pending application on the
tenor, outside repos and Spaces.

A request for changes preserves that audience. Only a new submission can
replace it. Adding another reviewer does not share old answers with them.

## Revocation and retries

Check access on the shard writer for each list, decision and retry. Revoke
an appointment in the same transaction as any write to that member's
membership record. Rejoining with an identical record or being appointed
again cannot restore access to earlier submissions. Revoking just the
appointment leaves the player in the World.

Store a digest of the request in the receipt, not a copy of the response.
An exact retry does not repeat the decision or bypass access checks. A
reviewer gets no application back after approval or refusal. Retrying a
request for changes cannot reveal an unshared revision or a final note.

The GM audit names the member whose appointment the owner granted or revoked.
For a decision it names the reviewer and World, not the applicant, answers
or notes.

Revocation stops subsequent access. It cannot recall text already read or
remove earlier versions from the shard log or backups.
