# Working screens and remaining gaps

The December 24 design has **39 active views**. The tables group phone layouts,
reading states and theme variants with the routes that serve them. `HomeBoard`
(the notice board) was set aside. This is a map of the [working web app](../apps/web/src/routes),
not a claim of visual parity, deployment or test results. `/design` is a gallery;
working pages never substitute sample data ([ADR 0020](adr/0020-appview-backed-web-screens.md)).

## Site and accounts

| Design views       | Working path                                                                                                                                                                                                                                        | Missing or narrower than designed                                                                       |
| ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| Main, PhoneHome    | `/`: resume public drafts and saved places, check player activity, see recent visits and Worlds posted in, watched or started here. Filter Discover by genre, language and recruiting.                                                              | Activity covers one host. No friend recommendations. Discovery filters cover the loaded page.           |
| Chrome             | World switcher with recent device visits and Worlds from public posts, watching or starting here, plus Find a World and Start a World links; Home, search, unread replies, account menu with profile, characters, appearance controls and Settings. | Switcher has no World roles, turns or applications.                                                     |
| SignIn             | `/sign-in`: handle or hosted short name, configured signup host, PDS consent and return to Motet.                                                                                                                                                   | No provider catalogue or account recovery inside Motet.                                                 |
| Profile, MyProfile | `/profile/[author]` by DID: profile, languages, record details, up to 20 recent public cards and search for the author’s public posts. Edit your own profile or manage your cards. Mute, block or report another player.                            | No shared Worlds, complete play history, visibility controls or private application list.               |
| Inbox, PhoneInbox  | `/inbox`: player activity, admitted public posts and direct replies. All, Needs you, Playing, Watching and Unread. Open an exact place, change scene notifications or mark posts read.                                                              | No members-only activity, mentions, announcement history, application reviewer queue or report updates. |
| Search             | `/search`: Worlds, posts, scenes, lore, characters and people. Phrases, operators, filters, sorting, paging and local saved searches.                                                                                                               | Public results only. Your public posts are not a list of memberships. No private index.                 |
| LanguagePicker     | Choose one World language or toggle several profile, discovery or search tags. Search native or English names without accents. Exact codes come first. Use arrows, Enter and Escape.                                                                | Limited catalogue. Existing unlisted tags survive a search. No interface translation.                   |
| InlineSelect       | The sentence picker remains in the gallery.                                                                                                                                                                                                         | Away uses separate controls. No character delegation.                                                   |
| ReportDialog       | Report an account or exact admitted public post. Confirm delivery to Motet only. Includes reports against World owners.                                                                                                                             | No private posts, attached context, GM queue or external escalation. Needs an eligible operator.        |

**Player activity.** Sign in to check activity in public Worlds on the
configured tenor. Home and the first page of **Inbox → All** load it once
your safety settings are available. **Your turn** shows the due date and
links to the scene. **Invitation** opens Members without accepting. Your
applications show pending, changes requested, accepted or declined. Only
you see these updates in activity. Open the form to read feedback. This
list does not require members-only play.

Each page checks up to four Worlds and four ordered scenes in total, not
four matches. Motet skips empty pages, checking at most three pages per
load. Even an empty list can offer **More activity**. This is current
status, not a history or a schedule sorted by deadline. New entries can
take time to appear.

Blocking or muting a World hides its activity. Muted words apply to World
names and scene titles. Changing safety settings restarts the list. Hiding
the tab clears it until Motet checks the account again. Hovering over an
activity or Inbox post link does not load its destination.

**Inbox filters.** **Needs you** keeps direct replies after you mark them
read. Its first page also shows turns, invitations and requests to revise
applications. The Inbox badge counts unread replies only. **Playing** means
you have an admitted public post in that World. **Watching** covers your
watches in other Worlds. Neither means membership.

**Unread** and **Mark all posts as read** cover posts across filters, never
player activity. The scene menu separates notification level, watching and
read status. Quiet hours do not hide activity or change counts.

With members-only play enabled, signed-in players can choose **Your Worlds →
Show memberships and invitations**. Home checks one page at a time with the
configured tenor. Invitations to public Worlds link to Members.
Private cards lead to `/play/continue`, not straight to a scene.
**Hide memberships** clears the directory results, not player activity.
Posts, watches and visits never supply a role.

### Settings

`/settings` links to sections by fragment. Browser preferences are shared by
accounts on the same device unless noted. They do not update a public profile.

| Section                | Working controls                                                                                                                                                                                                                | Not provided                                                                                        |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| Account                | Host, sign-in time, copy handle or DID, add and switch accounts. Sign out one or all accounts in this browser, or one account everywhere.                                                                                       | No sign-out at the account host. Verify reminder email under Notifications.                         |
| Manage invites         | Operators only, `/settings#invites` (also from `/admin`). List, refresh, issue, reveal and revoke hosted signup codes. Each permits 1–100 signups, default one.                                                                 | No World membership or general PDS administration. Revocation cancels unused places, not accounts.  |
| Profile                | Publish display name, pronouns, bio and languages from the active account.                                                                                                                                                      | No automatic listing of Worlds played or watched.                                                   |
| Language and time      | Date language, time zone, date format and clock.                                                                                                                                                                                | No translation or ordered language preferences for ranking search.                                  |
| Reading and appearance | Preview mode, face, 85–150% text size, paragraph style, density, contrast, decoration, focus and reduced effects.                                                                                                               | No account sync.                                                                                    |
| Writing                | Editor face, writing language, word count, public spellcheck and manual public drafts.                                                                                                                                          | No synced drafts or device storage for private drafts.                                              |
| Notifications          | Account defaults, World and scene overrides, watches, quiet hours with time zone and optional daily email. **Clear unavailable** removes unavailable watches and overrides after confirmation, without naming them.             | No push notifications. Saving quiet hours does not enable email.                                    |
| Privacy                | Pause or clear this browser’s recent public Worlds independently of saved places.                                                                                                                                               | No mention permissions.                                                                             |
| Moderation and safety  | Account-only mutes, blocks, muted words, content warnings, spoilers, report history and a separate operator queue. Mutes, blocks and words also hide or fold private scene posts; unavailable safety settings keep them closed. | No private-post reports or subscription to other moderation services. Filters do not revoke access. |
| Your data              | Review and export public posts, cards and profile by page. Delete individual records. Separately export local public drafts and places as JSON, delete drafts or clear places.                                                  | Not a repository backup, forum import or bulk deletion of published records.                        |

**Daily email reminder.** If the service is available, go to **Settings →
Notifications**, enter an address and choose **Send code**. This doesn’t
change your sign-in email or turn on reminders. Enter the eight digits
within 15 minutes and choose **Verify and enable**. If you leave the tab to
get the code or lose a reply, choose **Check email status** when you return.

Motet waits at least 24 hours after verification and between attempts. It
checks outside your quiet hours for new unread public posts in your Inbox.
The message links to Inbox and Settings. It contains no story text or
names. Turns, invitations, applications and members-only scenes never
trigger email. Reminders never mark posts read.

Use **Cancel verification** or **Turn off and remove address** even if
delivery is paused. Pausing the service or signing out does not remove a
verified address. A message already on its way can still arrive.

**Sign out everywhere** ends only the selected account’s Motet sessions.
If that player was active in another browser, sign back in there as the same
player to keep the other saved accounts. Posts in progress can still go
through. A new session cannot retry an unfinished private post.

**Your data** reads up to ten public records at a time from the account host,
including posts that never appeared in a scene. Download that page as JSON
for complete records or Markdown for text. Neither includes image files,
account settings or private play. Review and confirm the exact version before
deleting it. Quotes and copies can remain. Deleting a browser draft never
deletes a published post.

## Worlds

World links below use `/w/[world]` as their base, except `/new-world`
and links explicitly marked as site routes. Private play uses
`/play/continue`, not the public reader. Watching, admission history and a
saved link confer no membership.

**Renewing access.** An older session may lack a permission for membership,
World management, applications, player activity, turns, Away, lore, portrait
uploads, setup or private entry. **Update permissions** renews only the active
account. It keeps other browser accounts and returns without completing a
pending action. Interrupted renewals leave the session unchanged and
explain why. Switching accounts abandons the attempt. A World refusal is
not a request for consent, and renewal does not replace the separate
approval needed to read or post in a private scene.

| Design views                | Working path                                                                                                                                                                                               | Missing or narrower than designed                                                                             |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| CreateWorld                 | `/new-world`: name, handle and encrypted owner key. Public setup can preview table details, theme and recruiting, then save them separately after creation. Members-only setup requires separate approval. | No co-GM invitations or full World backup. A settings failure need not mean creation failed.                  |
| WorldHeader                 | Full and slim headers, World identity, language, join policy, watch, join or apply, navigation and settings.                                                                                               | No GM directory. Seeing Manage is not authorization.                                                          |
| WorldOverview, WorldHome    | Overview shows description, rules, table facts, content lines, tags, recruiting, scenes and a public owner announcement. Sign in for **Your scenes** (by cast) and your characters from public play.       | First scene page only. Check turns in the scene. No announcement history or replies.                          |
| JoinForm                    | `/apply`: acknowledge rules, join an open World or review and submit answers. Copy a public character’s name and optional summary by choice. Check status, edit, resubmit or withdraw.                     | No portraits, persistent drafts, lock on first read or automatic public character or opening post.            |
| Manage                      | `/manage`: public World owners review applications, manage invitations, archive or reopen, and edit details, rules, language, tags, theme, recruiting, locations, arcs and an announcement.                | No GM moderation, general role editor, transfer of ownership, World deletion or conversion between audiences. |
| Members                     | `/members`: check status, accept or decline, leave, see who is away. Owners can verify, invite or remove a player, cancel invitations and appoint or revoke application reviewers.                         | No public roster, absence calendar or watcher counts.                                                         |
| WorldSettings               | `/settings` within the World: Away, browser appearance overrides, notifications, up to four of your played cards with counts and management links, membership and leave confirmation.                      | No GM movement rights or card retirement.                                                                     |
| Characters, PhoneCharacters | `/characters`: search, Everyone or Yours, list or cards grouped by affiliation. Recent personal cards and `/characters/new` are separate from the World directory.                                         | Not a roster of approved, pending or retired characters.                                                      |
| CharacterSheet, PhoneSheet  | Public portrait, facts, biography, relationships, player and record. World sheets include scenes, post counts and a **Write as** shortcut where available. Authors can manage their cards.                 | No GM-only secrets, card approvals or private portraits.                                                      |
| Lore                        | `/lore`: searchable tree, stubs, facts, tables, links, spoilers, history and permission-checked publishing, restore and delete.                                                                            | Public pages only. Suggestions are copied to share, not delivered to a review queue.                          |

**Away.** In a public World’s settings, switch on Away and choose **Share Away
status** to skip suggested turns. A note and return date are optional. Without
a date, switch Away off when you return. Only current World members can see
these details under **Members → Show away players**. A cast entry or invitation
is not enough.

**Characters.** Start a card from Characters or **Create a character** in a
public scene. After public setup, the owner gets the same shortcut once the
correct World appears and is not archived. For a member, the application
page links to **Your characters here**, not the full personal collection.

The browser previews a centred 3:4 crop of a JPEG, PNG or WebP
(up to 10 MiB). Publishing makes the card and cropped JPEG public, even
before the character appears in a scene. The player can change or remove
the portrait. If it cannot load, readers see initials.

If you started in a scene, **Write as** returns there. It can select the card
in an empty composer. It never replaces a saved draft’s speaker or sends a
post. Only visible, admitted public play puts a card in the World directory.

On your World character sheet, **Scenes** links to admitted appearances.
For **Write as**, the scene must be open, in the first 100 public scene
results and still list you in the cast. Motet also checks that you’re a
current member or owner and the World is public and not archived. If it
can’t confirm those details, you can still follow the reading link. The
World checks again when you post.

**Public World themes.** The advanced editor uses a labelled sample to preview
colours, typography, surfaces, layout and custom ornaments. **Apply** only
updates the local draft in Manage → Theme. Use **Save changes** there to
publish it with the other settings. The embedded editor does not share the
standalone editor’s saved draft. It accepts limited vector paths, not
arbitrary SVG, CSS or background images. Export omits the World title.

In a public World, the owner can preview **Earlier versions** and choose
**Restore theme** before saving. Only the theme changes, not rules or other
settings. The list covers recent, distinct themes for the same profile,
not every save or a members-only history.

**Recruiting and decisions.** Public Worlds can require invitations, allow open
joining or accept applications. Owners set a notice, seats and deadline. Forms
require **character name and posting pace**. Owners can edit labels, add and
reorder questions, limit long answers and offer numeric or choice fields.

Applicants can read their own answers. By default, only the owner reviews
them. On the final step, applicants can share this submission with the current
reviewers. The form does not list their identities. Appointing someone later
never shares earlier answers. Each resubmission starts with sharing off.

Owners use **Members → Manage reviewers** to appoint ordinary members.
Reviewers use **Members → Applications → Review applications** to see only
submissions shared with them. Like the owner, they can ask for changes,
decline or approve. They gain no other permissions. Revoking review access
does not remove the player from the World.

The deadline stops open joins, new applications and unrequested edits.
Review, withdrawal and requested changes can continue. Approval requires the
current terms and exact submission; a theme change alone does not invalidate
it. Approval adds a member, not a cast entry. Outstanding invitations count
against seats; pending applications do not.

**Members-only Worlds** require an invitation. At `/play/continue`, eligible
owners can manage invitations and choose **Manage World → About and rules**.
There is no private theme editor, recruiting form or Away status.

**Archive World** and **Reopen World** are separate owner decisions in Manage
for both audiences. Save or discard edits before confirming. Archiving keeps
reading access but stops joining, opening scenes and posting. Posts already
admitted can still appear. Reopening resumes play in open scenes under the
saved rules. This does not back up the World or archive individual scenes.
Older Worlds with a private profile and public scenes cannot be archived.

## Scenes

| Design views                                       | Working path                                                                                                                                      | Missing or narrower than designed                                                                        |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Play, PhonePlay                                    | `/play`: public scenes grouped by location. Filter by location, arc or Closed. Signed in, use Yours (cast) or Saved (this device).                | Counts and filters cover the loaded page. No filters for turns or joinable scenes.                       |
| NewScene                                           | `/play/new`: title, optional location and arc, cast including opener, In order or Free. Review and send an optional opening post separately.      | No character invitations or per-scene audience picker.                                                   |
| Scene, SceneReading, PhoneScene                    | `/play/[scene]`: lanes, focus, cast, turns, bylines, paging, reply links, records, save place, copy link and download visible posts on this page. | Mark unread moves the browser bookmark. No automatic last-visit history, timed alerts or personal notes. |
| SceneWriting, PhoneWriting                         | Public composer: expand or fold, speaker, lane, reply or quote, formatting, word count, Typst preview, saved drafts and a roll request.           | No post images, edits or GM roll requests. Private drafts stay in the tab; bylines name players.         |
| PostStates                                         | Sending, pending, refused and admitted status, safety folds and exact author deletion.                                                            | No GM removal or full event timeline. A refused public submission can still exist on the author’s PDS.   |
| SceneHollow, SceneKepler, SceneLedger, PhoneHollow | The same reader uses the World’s saved preset, colours and typography subject to reader preferences.                                              | No uploaded World backgrounds. Example Worlds are not working routes.                                    |

**Cast.** While opening or editing a public scene, the owner can use
**Choose from members** to see ordinary members not already in the cast.
This checks ownership on request. A GM can have permission to edit the cast
without access to the roster. Manual entry by handle or DID still works.
Hiding the tab clears the member list. Saving publishes the selected DIDs.

**Public scenes.** Archived locations and arcs still work as filters.
Only active selections carry over from Play to **Open scene**. Choosing a
character adds the player to the cast, not the character. Opening the scene
publishes its details and cast, not the opening text. The author can choose a
speaker and post separately. A failed post does not cancel the scene.

**Suggested turns.** Choose **In order** to arrange the public cast and ask
for a post within 3, 7 or 14 days. In the scene, current World members can
check who is up and when a post is due. That player can pass or advance the
turn with a new, admitted in-character post. An owner or GM with cast editing
permission can assign it to an eligible player. A late turn never passes by
itself. Players can still post out of turn. **Free** scenes, older scenes
without a turn order and members-only scenes have no turns.

**Members-only scenes** open at `/play/continue`. An optional directory
label does not grant access. Owners confirm before leaving a draft or its
review. While Motet prepares or opens the scene, **Manage World**, **Find
scenes** and **Back to member access** are disabled. The reader applies
account mutes, blocks and muted words, and keeps posts closed until safety
settings load; if they fail, posts stay closed.

See the [architecture](architecture/overview.md#joining-a-world-and-playing) for
storage and authorization and the [acceptance table](testing.md#acceptance-tests)
for test boundaries and gaps.
