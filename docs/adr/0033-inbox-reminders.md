# 0033. Send Inbox reminders only with separate consent

Status: Accepted

A player may use a shared mailbox for sign-in. Neither the PDS address nor
an old notification preference tells us where the player wants reminders.
Keep account mail at the PDS. Require the player to enter an address in
Motet and confirm a code from that mailbox before enabling reminders.

## What can trigger a reminder

Use only new, unread public posts visible in that player’s Inbox. Never use
turns, invitations, applications or members-only play. A reminder says there
are unread public posts and links to Inbox and Settings. It names no World,
scene, player or post. The mail provider can still see the recipient and
the message.

Start at the archive position the AppView has applied at verification.
Compare the first observation of each exact admission (URI and CID) with
the last position checked. A post date can be wrong, and the same admission
can arrive again under a newer revision. Neither should make old posts new.

## Delivery and recovery

Wait at least 24 hours after verification and between attempts. Defer the
check during quiet hours. Before contacting the mail provider, commit the
new position and the next check time. If the provider accepts a message but
loses the reply, retrying could send it twice. We accept a missed reminder
instead. Sending never marks a post read.

Pausing delivery keeps verified addresses. Players can still cancel a code
or remove an address. Removal stops future attempts, not a message the
AppView has already committed to send.

Keep consent in service state, not the [projections](0007-projections.md).
Restoring an old database can undo a removal or repeat an attempt. Keep
delivery off after a restore until current consent and the last checks are
confirmed. If either is uncertain, discard the affected settings and ask
those players to verify again.
