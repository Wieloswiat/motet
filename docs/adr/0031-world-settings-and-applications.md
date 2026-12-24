# 0031. Publish World settings without publishing applications

Status: Accepted. Replaces the application Space in [0015](0015-opensocial-group.md)
for hosted Worlds. Narrows the retry rule in [0021](0021-single-use-member-tokens.md).

A player needs to see the rules and questions before joining. That does not
make the answers public. A Space credential lets its holder read the whole
Space. Sharing one Space with GMs would expose other people's answers.
A Space per application would need separate credentials for nonmembers.

## World settings

The owner saves the group profile and Motet settings together on the tenor.
Keep the profile in the meta Space. Write `at.motet.pilot.worldConfig/self`
to the World repo if the profile is public, otherwise to the GM Space. A save
cannot change the audience.

The public records reach the AppView by different routes. Match the World DID
and the profile CID before showing the settings. Never attach them to a beta
[about record](0028-atmosphere-groups-beta.md). A profile alone cannot opt a
World into open joining or applications.

## Applications

Keep each application on the tenor, outside all repos and Spaces. Let the
applicant read their own answers. Only the current owner with the required
World grants may list and review active applications. A GM role alone gives
no access. Audit the owner's decision in the GM Space, not the applicant's
submission. The [audit record](0018-world-service-auth.md) identifies the
reviewer, action, World and time. Omit the applicant, answers and notes.

Accept only the exact submission under the same terms. A change to the rules
matters; a new theme does not. Grant membership in the same transaction.
On withdrawal, acceptance or refusal, remove the questions and answers from
current state. A refusal may keep the owner's note. An identical retry checks
access again and returns current status, never an old copy of the answers.

The AppView and tenor process the text. The tenor encrypts applications
and receipts with its master key, but storage keys identify the World and
applicant. The [shard log](0014-tenor-state-in-slatedb.md) and backups can
retain earlier versions. Anyone with those copies and the master key can
still read them. This is not end-to-end encryption or erasure.
