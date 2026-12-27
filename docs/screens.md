# Working screens and remaining gaps

The December 24 design has **39 active views**. The tables group phone layouts,
reading states and theme variants with the routes that serve them. `HomeBoard`
(the notice board) was set aside. This is a map of the [working web app](../apps/web/src/routes),
not a claim of visual parity, deployment or test results. `/design` is a gallery;
working pages never substitute sample data ([ADR 0020](adr/0020-appview-backed-web-screens.md)).

## Site and accounts

| Design views       | Working path                                                                                                                                                                                                                                        | Missing or narrower than designed                                                                 |
| ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| Main, PhoneHome    | `/`: resume public drafts and saved places, check player activity, see recent visits and Worlds posted in, watched or started here. Filter Discover by genre, language and recruiting.                                                              | Activity covers one host. No friend recommendations. Discovery filters cover the loaded page.     |
| Chrome             | World switcher with recent device visits and Worlds from public posts, watching or starting here, plus Find a World and Start a World links; Home, search, unread replies, account menu with profile, characters, appearance controls and Settings. | Switcher has no World roles, turns or applications.                                               |
| SignIn             | `/sign-in`: search Motet and Bluesky as you type a handle. Choose a suggestion or enter a full handle or hosted short name. Continue to the account host for consent.                                                                               | Suggestions can be incomplete. Signup uses one configured host. No recovery inside Motet.         |
| Profile, MyProfile | `/profile/[author]` by DID: bio, languages, record details, links to up to 20 recent public cards and search for public posts. Edit your profile or manage cards. Copy card links. Mute, block or report another player.                            | No shared Worlds, complete play history, visibility controls or private application list.         |
| Inbox, PhoneInbox  | `/inbox`: player activity, admitted public posts and direct replies. All, Needs you, Playing, Watching and Unread. Open an exact place, change scene notifications or mark posts read.                                                              | No members-only activity, mention alerts, announcement history, reviewer queue or report updates. |
| Search             | `/search`: Worlds, posts, scenes, lore, characters and people. Phrases, operators, filters, sorting, paging and local saved searches.                                                                                                               | Public results only. Your public posts are not a list of memberships. No private index.           |
| LanguagePicker     | Choose one World language or toggle several profile, discovery or search tags. Search native or English names without accents. Exact codes come first. Use arrows, Enter and Escape.                                                                | Limited catalogue. Existing unlisted tags survive a search. No interface translation.             |
| InlineSelect       | The sentence picker remains in the gallery.                                                                                                                                                                                                         | Away uses separate controls. No character delegation.                                             |
| ReportDialog       | Report an account or exact admitted public post. Confirm delivery to Motet only. Includes reports against World owners.                                                                                                                             | No private posts, attached context, GM queue or external escalation. Needs an eligible operator.  |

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
Private cards open `/play/continue`. Motet checks the selected World again.
The choice stays out of the URL and does not survive a reload.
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
| Writing                | Editor face, writing language, word count, public spellcheck and manual public drafts.                                                                                                                                          | No public draft sync. Manage protected drafts in the scene.                                         |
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
World management, applications, player activity, turns, Away, lore, themes,
character listings, portrait uploads, setup or private play. **Update
permissions** renews only the active account. It keeps other browser accounts
and returns without completing a pending action. Interrupted renewals leave
the session unchanged and explain why. Switching accounts abandons the
attempt. A World refusal is not a request for consent. Renewal does not
replace the separate approval to read or post in a private scene.

| Design views                | Working path                                                                                                                                                                                                      | Missing or narrower than designed                                                            |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| CreateWorld                 | `/new-world`: name, handle and encrypted owner key. Preview public table details, theme, recruiting and character sheet, then save them separately after creation. Members-only setup requires separate approval. | No co-GM invitations or full World backup. A settings failure need not mean creation failed. |
| WorldHeader                 | Full and slim headers, World identity, language, join policy, watch, join or apply, navigation and settings.                                                                                                      | No GM directory. Seeing Manage is not authorization.                                         |
| WorldOverview, WorldHome    | Overview shows description, rules, table facts, content lines, tags, recruiting, scenes and a public owner announcement. Sign in for **Your scenes** (by cast) and your cards in the World directory.             | First scene page only. Check turns in the scene. No announcement history or replies.         |
| JoinForm                    | `/apply`: acknowledge rules, join or submit answers. Copy a public card’s name and optional summary. Request a character draft on acceptance. Check status, edit, resubmit or withdraw.                           | No portraits, autosaved applications, lock on first read or automatic publication.           |
| Manage                      | `/manage`: public World owners review applications, manage invitations, archive, reopen or delete. Edit details, rules, language, tags, theme, recruiting, character sheet, locations, arcs and an announcement.  | No GM moderation, general role editor, ownership transfer or conversion between audiences.   |
| Members                     | `/members`: check status, accept or decline, leave, see who is away. Owners can verify, invite or remove a player, cancel invitations and appoint or revoke application reviewers.                                | No public roster, absence calendar or watcher counts.                                        |
| WorldSettings               | `/settings` within the World: Away, browser appearance overrides, notifications, up to four of your directory cards with counts and management links, membership and leave confirmation.                          | No GM movement rights or card retirement.                                                    |
| Characters, PhoneCharacters | `/characters`: World directory, search, Everyone or Yours, list or cards by affiliation. Add an existing public card or start one at `/characters/new`. Members-only directory at `/play/continue`.               | Not a roster of approved, pending or retired characters.                                     |
| CharacterSheet, PhoneSheet  | Classic or custom fields. Public portraits, player links and record details. World sheets show assignments, appearances and **Write as** where available. Private sheets open from the members-only directory.    | No GM-only secrets, card approvals or private portraits.                                     |
| Lore                        | `/lore`: searchable tree, stubs, facts, sections, lists, callouts, tables, links, spoilers and history. Preview and suggest edits. With permission, publish, restore or delete.                                   | Public history only. Suggestions are copied to share, not sent for review.                   |

**Away.** In a public World’s settings, switch on Away and choose **Share Away
status** to skip suggested turns. A note and return date are optional. Without
a date, switch Away off when you return. Only current World members can see
these details under **Members → Show away players**. A cast entry or invitation
is not enough.

**Character sheets.** During setup or in **Manage → Character sheet**, choose
Classic or replace the eight optional fields with up to 12 of your own.
Preview short or long text, number and choice fields. Both styles include a
name and summary. Changes apply to new characters, not existing sheets.

**Public characters.** The site’s `/characters` page manages your public
cards across Worlds. Share `/characters/public/[author]/[rkey]` even before
you play. In a World, choose **Add existing character** to list one of your
cards without changing its fields. Anyone can see the link to the World.

**New character** in a public World uses its sheet. You can also start after
public setup or in a scene where you have no assigned characters. **Publish
character** makes the card public, then asks the World to list it. If only
the second step fails, choose **Retry World listing**. The card is already
public.

For a portrait, preview a centred 3:4 crop of a JPEG, PNG or WebP up to
10 MiB. Publishing shares the cropped JPEG. You can change or remove it.
Readers see initials if the portrait cannot load.

Edits affect every listing of the card. The author or World owner can
**Remove listing** without deleting the card. Characters with visible,
admitted posts still appear in the directory. Only posts count as appearances.

On your World sheet, **Scenes → In the cast** offers **Write as** even before
your first post. Appearances can also offer it if you have no assigned
character there. Motet checks the first 100 public scenes for open scenes,
your place in the cast and current membership in an unarchived World.
**Write as** can also return you to the scene where you started a card.
It never sends a post or replaces a saved draft’s speaker.

**Public links.** In a public post, use **Mention** (Ctrl+K or ⌘K) to find a
player or character, or **Insert link** to find Lore or a scene. The picker
searches Motet, not Bluesky. It also works in Lore and public character
prose. Outside a World it offers only players and characters. Mentions are
links, not notifications. Posts with links use a formatted preview instead
of the separate Typst preview.

In public Lore, **Copy page link** follows edits. **Copy revision link** and links
copied from headings point to the displayed revision. If it’s unavailable,
Motet won’t substitute the latest text. **Mentioned in** and subpages show
current relationships even when you’re reading an older revision. Spoilers
fold public text; they don’t restrict who can read it.

**Public World themes.** The advanced editor uses a labelled sample to preview
colours, typography, surfaces, layout and custom ornaments. **Apply** only
updates the local draft in Manage → Theme. Use **Save changes** there to
publish it with the other settings. The embedded editor does not share the
standalone editor’s saved draft. It accepts limited vector paths, not
arbitrary SVG, CSS or background images. Export omits the World title.
Under **Your themes**, save public copies in your account for reuse. Editing
or deleting one does not change Worlds that used it.

In a public World, the owner can preview **Earlier versions** and choose
**Restore theme** before saving. Only the theme changes, not rules or other
settings. The list covers recent, distinct themes for the same profile,
not every save or a members-only history.

**Recruiting and decisions.** Public Worlds can require invitations, allow open
joining or accept applications. Owners set a notice, seats and deadline. Forms
require **character name and posting pace**. Owners can edit labels, add and
reorder questions, limit long answers and offer numeric or choice fields.

Under **Character sheet → From applications**, choose which answers to copy
to the summary or compatible sheet fields. On the final application step,
players can review the mapping and opt to keep a private character draft if
accepted. It includes the character’s name, never the posting pace. Changes
to the template or mapping require resubmission before approval.

Only the accepted player can open the draft. Use **Characters → Check
application and draft** to review, edit and publish it, or discard it.
Motet requests removal of the draft after listing the card. Leaving or being
removed from the World also clears it.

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

**Members-only Worlds** require an invitation. At `/play/continue`, choose
a hosted World or enter its DID. Accepting an invitation does not open a
scene. The owner can manage invitations, edit the character sheet template
and choose a theme.

- **Overview.** All current members see the World’s name, description,
  language, genre, tags, game system, pace, post length, rules, content
  limits and theme. This includes future edits. Only the owner can manage
  these settings. There is no public theme library or version history here.
- **Lore.** Search titles and text, then follow links between pages. Use
  **Back to last page** or **Back to results** to return without leaving
  the World. Motet checks access again before showing the page or results.
  Only the owner can edit. Preview changes and
  compare a conflicting edit with the latest page. There are no public
  links, suggestions or earlier versions.
- **Characters.** Filter a page by name or player DID. Create, edit or remove
  your own characters. The owner can also remove characters. Private sheets
  never appear in public profiles, cards or search.
- **Away.** Share your status with current members or clear it. To read
  other players’ notes, choose **Show away players**. A suggested turn
  never includes an Away note.

**Archive World** and **Reopen World** are separate owner decisions in Manage
for both audiences. Save or discard edits before confirming. Archiving keeps
reading access but stops joining, opening scenes and posting. Posts already
admitted can still appear. Reopening resumes play in open scenes under the
saved rules. This does not back up the World or archive individual scenes.
Older Worlds with a private profile and public scenes cannot be archived.
**Delete World** removes the World from its host, not players’ public cards
or copies elsewhere. Unlike archiving, deletion cannot be undone.

## Scenes

| Design views                                       | Working path                                                                                                                                                       | Missing or narrower than designed                                                                        |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------- |
| Play, PhonePlay                                    | `/play`: public scenes grouped by location with cast and assignment counts. Filter by location, arc or Closed. Signed in, use Yours (cast) or Saved (this device). | Counts and filters cover the loaded page. No filters for turns or joinable scenes.                       |
| NewScene                                           | `/play/new`: title, cast including opener, In order or Free. Optional location, arc and assignments. Review and send an optional opening post separately.          | No invitations to join the World from the cast editor or per-scene audience picker.                      |
| Scene, SceneReading, PhoneScene                    | `/play/[scene]`: lanes, focus, cast, turns, bylines, paging, reply links, records, save place, copy link and download visible posts on this page.                  | Mark unread moves the browser bookmark. No automatic last-visit history, timed alerts or personal notes. |
| SceneWriting, PhoneWriting                         | Public composer: expand or fold, speaker, lane, reply or quote, formatting, links, word count, preview, saved drafts and a roll request.                           | No post images, edits or GM roll requests.                                                               |
| PostStates                                         | Sending, pending, refused and admitted status, safety folds and exact author deletion.                                                                             | No GM removal or full event timeline. A refused public submission can still exist on the author’s PDS.   |
| SceneHollow, SceneKepler, SceneLedger, PhoneHollow | The same reader uses the World’s saved preset, colours and typography subject to reader preferences.                                                               | No uploaded World backgrounds. Example Worlds are not working routes.                                    |

**Cast.** Choose characters first or add players directly. Adding a character
includes the player. Removing the character keeps the player; removing the
player drops all their assignments. Casting does not grant membership.

If you have assigned characters in the scene, use one of them for each
in-character post. Otherwise you can narrate or, in public scenes, choose a
card of your own. Out-of-character posts always use your player identity.
If your assigned public cards are unavailable, ask for a cast change.

**Public scenes.** Archived locations and arcs still work as filters.
Only active selections carry over from Play to **Open scene**. Opening
publishes the scene, cast and assignments, not the opening text. The author
reviews the speaker and sends the post separately. A failed post does not
cancel the scene. The reader shows the scene without waiting for permission
to edit it. The cast links available characters to their public cards.

When opening or editing a public scene, choose **World characters** or
**My characters**. Only the owner can **Choose from members** to see ordinary
members not yet in the cast. A GM may edit a cast without roster access.
Manual entry by handle or DID still works. Hiding the tab clears the member
list. Saving publishes the selected DIDs and character references.

**Suggested turns.** Choose **In order** to arrange the cast and ask for a
post within 3, 7 or 14 days. In either kind of World, check the scene for
whose turn it is and when a post is due. That player can pass or advance
the turn with a new, admitted in-character post. The owner can assign it to
an eligible player. In public scenes a GM can also assign turns with cast
editing permission. A late turn never passes by itself. Players can still
post out of turn. **Free** scenes and older scenes without an order have
no turns.

**Members-only scenes.** The owner can share a directory label with all
World members. Motet never fills it from the title. **Choose characters**
uses only this World’s members-only directory. Opening fixes the cast,
assignments and character names. Bylines keep those names even after edits
or removal. Owners confirm before leaving a draft or its review.

At `/play/continue`, approve the scene list separately from reading a scene.
If a scene is missing from **Shared scenes**, choose **Browse all scenes**.
A short code distinguishes scenes with the same label or no label. It is not
a link. Filter the current page by label or code. **Previous scenes** and
**More scenes** each fetch a page and apply the same filter. Choosing a scene,
approving access and reloading do not open it. Choose **View scene** to read it.

Use **Focus** or filter by lane. Posts stay closed until safety settings
load. Mutes apply to both source and formatted text. Show both lanes and
choose **Mark as read** to save progress through the last place on the page.
Your furthest mark follows your account across devices. Reading alone never
moves it. It does not update the Inbox or send reminders.

Approve posting separately. Use **Quote** on a visible, unmuted post to
add a short excerpt above your draft without linking to the post. Check the
preview before sending. Private links stay inactive. Reloading loses unsaved
changes.

**Protected drafts.** Choose **Save draft** to keep one encrypted copy of
your text on Motet for this scene. Only your account can load it.
On another device, sign in with the same account, select the scene, approve
posting and choose **Load draft**. Motet never saves or loads automatically.
Only text carries over. Check your speaker, lane and roll before sending.

If a save is uncertain or another device made changes, choose **Load draft**
to compare. Confirm before replacing either copy. To remove the saved copy,
choose **Delete saved draft** and confirm. This keeps the text in the
editor. Backups can retain older copies.

Saving or loading never sends a post. Posting leaves the saved draft in
place. After an uncertain send, check the original attempt instead of
composing a second post. A new login cannot take over that attempt.

See the [architecture](architecture/overview.md#joining-a-world-and-playing) for
storage and authorization and the [acceptance table](testing.md#acceptance-tests)
for test boundaries and gaps.
