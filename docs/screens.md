# Working screens and remaining gaps

The December 24 design has **39 active views**. The tables group phone layouts,
reading states and theme variants with the routes that serve them. `HomeBoard`
(the notice board) was set aside. This is a map of the [working web app](../apps/web/src/routes),
not a claim of visual parity, deployment or test results. `/design` is a gallery;
working pages never substitute sample data ([ADR 0020](adr/0020-appview-backed-web-screens.md)).

## Site and accounts

| Design views       | Working path                                                                                                                                                                                                                   | Missing or narrower than designed                                                                |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------ |
| Main, PhoneHome    | `/`: resume public drafts and saved places, check player activity, see recent visits and Worlds posted in, watched or started here. Filter Discover by genre, language and recruiting.                                         | Activity covers one host. No friend recommendations. Discovery filters cover the loaded page.    |
| Chrome             | World switcher with recent device visits and Worlds from public posts, watching or starting here, plus Find a World and Start a World links; Home, search, Inbox count, profile, characters, appearance controls and Settings. | The switcher checks private activity on request. See Home or Inbox for public turns.             |
| SignIn             | `/sign-in`: search Motet and Bluesky as you type a handle. Choose a suggestion or enter a full handle or hosted short name. Continue to the account host for consent.                                                          | Suggestions can be incomplete. Signup uses one configured host. No recovery inside Motet.        |
| Profile, MyProfile | `/profile/[author]` by DID: bio, languages, record details, links to up to 20 recent public cards and search for public posts. Edit your profile or manage cards. Copy card links. Mute, block or report another player.       | No shared Worlds, complete play history, visibility controls or private application list.        |
| Inbox, PhoneInbox  | `/inbox`: player activity, admitted public posts, direct replies and optional mentions. All, Needs you, Playing, Watching and Unread. Open an exact place, change scene notifications or mark posts read.                      | No review queue or report updates. Member announcements are separate from post notifications.    |
| Search             | `/search`: Worlds, posts, scenes, lore, characters and people. Phrases, operators, filters, sorting, paging and local saved searches.                                                                                          | Public results only. Your public posts are not a list of memberships. No private index.          |
| LanguagePicker     | Choose one World language or toggle several profile, discovery or search tags. Search native or English names without accents. Exact codes come first. Use arrows, Enter and Escape.                                           | Limited catalogue. Existing unlisted tags survive a search. No interface translation.            |
| InlineSelect       | The sentence picker remains in the gallery.                                                                                                                                                                                    | Away and borrowing an NPC use separate controls.                                                 |
| ReportDialog       | Report an account or exact admitted public post. Confirm delivery to Motet only. Includes reports against World owners.                                                                                                        | No private posts, attached context, GM queue or external escalation. Needs an eligible operator. |

**Public World activity.** Sign in to check activity in public Worlds on the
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

**Inbox filters.** **Needs you** shows direct replies and any highlighted
mentions, even after you mark them read. Its first page also shows turns,
invitations and requests to revise applications. **Playing** means you have
an admitted public post in that World. **Watching** covers your watches in
other Worlds. Neither means membership.

To include mentions, turn on **Settings → Notifications → Highlight public
mentions**. This only highlights posts you already receive under **All posts**.
It does not change email reminders. The Inbox badge counts unread
public replies and highlighted mentions, once per post. Home shows up to
three under **Needs you**.

Marking all posts read covers public posts across filters, never turns
or invitations. The scene menu separates notification level, watching and
read status. Quiet hours do not hide activity or change counts.

**Memberships.** With members-only play enabled, sign in and choose **Your
Worlds → Show memberships and invitations**. Home checks one page at a time
with the configured tenor. Invitations to public Worlds link to Members.
Members-only Worlds open `/play/continue`. Motet checks the selection again.
The choice stays out of the URL and does not survive a reload.
**Hide memberships** clears the directory results, not player activity.
Posts, watches and visits never supply a role.

**Private activity.** With members-only play enabled, choose **Check private
activity** on Home, in the World switcher or on the first page of these
Inbox filters:

- **All** shows invitations, unread scenes and your turns.
- **Needs you** shows invitations and your turns.
- **Unread** shows scenes with posts beyond your saved place. Older posts
  can count. Public read marks, badges and email reminders stay separate.

Use **More Worlds** or **More scenes** within a World. Members see a
scene code and any shared label, not the title or posts. Invitees see no
scenes. Choosing a scene takes you to `/play/continue` without granting
access. Hiding the tab clears the list. After you approve scene reading,
choose **Continue from saved place** to skip straight to unread posts.

**Show private activity automatically on this browser** is off by default.
Turn it on to check once when you visit Home or these Inbox views. The
World switcher still waits for you to ask. Automatic checks never open
scenes or load announcements. **Hide activity** clears the current view,
not the preference. Turn the switch off to stop future checks. The browser
keeps this choice for your account after sign-out. Avoid shared devices.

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
| Notifications          | Account defaults, World and scene overrides, watches, mention highlights, quiet hours and optional daily email. **Clear unavailable** removes unavailable watches and overrides after confirmation, without naming them.        | No push notifications. Saving quiet hours does not enable email.                                    |
| Privacy                | Pause or clear this browser’s recent public Worlds independently of saved places.                                                                                                                                               | You can turn off mention highlights, not prevent others naming you in a public post.                |
| Moderation and safety  | Account-only mutes, blocks, muted words, content warnings, spoilers, report history and a separate operator queue. Mutes, blocks and words also hide or fold private scene posts; unavailable safety settings keep them closed. | No private-post reports or subscription to other moderation services. Filters do not revoke access. |
| Your data              | Review and export public posts, cards and profile by page. Delete individual records. Export local public drafts and places as JSON, delete drafts or clear places. Load personal notes by World ID.                            | Not a repository backup, forum import or bulk deletion of published records.                        |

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

**My notes** opens one personal notebook per World from its overview or
while writing a post. Only your account can load it. Choose **Save notes**
while the World is active to keep a copy across devices. Motet encrypts
notes on the server, not end to end. Nothing saves automatically. If a save
is uncertain, choose **Check saved notes** and compare before replacing them.

Keep the World ID. Enter it in **Settings → Your data → Personal notes**
and choose **Load notes** to copy or delete them, even after leaving or
archiving. Neither export includes personal notes.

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

| Design views                | Working path                                                                                                                                                                                                                             | Missing or narrower than designed                                                              |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| CreateWorld                 | `/new-world`: name, handle and encrypted owner key. Preview public table details, theme, recruiting and character sheet, then save them separately after creation. Members-only setup requires separate approval.                        | No co-GM invitations or full World backup. A settings failure need not mean creation failed.   |
| WorldHeader                 | Full and slim headers, World identity, language, join policy, watch, join or apply, navigation and settings.                                                                                                                             | No GM directory. Seeing Manage is not authorization.                                           |
| WorldOverview, WorldHome    | Overview shows description, rules, table facts, content lines, tags, recruiting, scenes and a public owner announcement. Sign in for **Your scenes** (by cast) and your cards in the World directory.                                    | First scene page only. No history or replies for the public announcement.                      |
| JoinForm                    | `/apply`: acknowledge rules, join or submit answers. Copy a public card’s name and optional summary. Request a character draft on acceptance. Check status, edit, resubmit or withdraw.                                                  | No portraits, autosaved applications, lock on first read or automatic publication.             |
| Manage                      | `/manage`: GM desk. Owners review applications, manage invitations, archive, reopen or delete. Edit details, rules, language, tags, theme, recruiting, character sheet, locations, arcs and a public announcement.                       | No ownership transfer. Making a public World members-only requires separate setup and consent. |
| Members                     | `/members`: check status, accept or decline, leave, see who is away. Owners can verify, invite or remove a player, cancel invitations and appoint or revoke application reviewers.                                                       | No public roster, absence calendar or watcher counts.                                          |
| WorldSettings               | `/settings` within the World: Away, browser appearance overrides, notifications, up to four of your directory cards with counts and management links, membership and leave confirmation.                                                 | No GM movement rights. Retire characters from their sheets.                                    |
| Characters, PhoneCharacters | `/characters`: World directory, search, Everyone or Yours, list or cards by affiliation. Add an existing public card or start one at `/characters/new`. Members-only directory at `/play/continue`.                                      | Review requests in the GM desk, not this directory.                                            |
| CharacterSheet, PhoneSheet  | Classic or custom fields and optional portraits. Public cards include player links and record details. World sheets show assignments, appearances and **Write as** where available. Private sheets open from the members-only directory. | No GM-only fields. A members-only portrait stays with the private sheet.                       |
| Lore                        | `/lore`: searchable tree, stubs, facts, sections, lists, callouts, tables, links, spoilers and history. Preview and suggest edits. With permission, publish, restore or delete.                                                          | Suggestions are copied to share, not sent for review.                                          |

**GM desk.** In a public World, open **Manage**. In a members-only World,
owners use **Manage World** and co-GMs use **GM desk**. From the desk,
the owner can choose **Manage co-GMs**, select a member and assign Scenes,
Characters, Lore and Moderation separately. Review and confirm the changes.
None of these duties lets a co-GM invite players, edit World settings or
review applications. **Revoke all duties** keeps the player in the World and
works even when archived. Leaving and rejoining does not restore duties.

In **World moderation**, the owner and Moderation co-GMs can suspend or
reinstate a player. Only the owner can act on co-GMs. Suspension stops new
posts, edits, rolls and turns in that World, even after rejoining. It does
not remove posts, take away duties or stop reading. World moderators cannot
see reports sent to Motet through this screen.

**Campaign** is for current members only. In a public World, use
`/w/[world]/campaign`. In a members-only World, open **Campaign** at
`/play/continue`.

- The owner and Lore co-GMs maintain the timeline, locations and
  relationships. **GM notes** opens a separate collection only they can
  read, including notes written before their appointment.
- Under **Journals**, members write their own entries for the whole table.
  Lore editors can remove but not rewrite another player’s journal.
- The owner and Scenes co-GMs schedule **Sessions** in device time. Use
  **Calendar** to browse months and days with matching sessions in your
  preferred time zone. **All dates** returns to the upcoming and past lists.
  Members see who chose **Going**, **Maybe** or **Not going**. Changing
  the start clears replies.
- The owner and Scenes co-GMs can pin plain text under **Announcements**. Choose
  **Check member announcements** on Overview to see up to three recently
  updated pins. For members-only Worlds, you can also check them in
  **Inbox → All** under private activity. These are separate from the
  public announcement. They don’t send email.

Link entries only within the same collection. Announcements don’t support
links. Remove incoming links before deleting an entry. Archived campaigns
are read-only.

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

**Character approval.** Approval is off by default. In **GM desk → Character
review → Review characters**, only the owner can choose **Require approval**.
This applies to new character assignments, not to listing a card or joining
the World.

On your listed public card in that World or your members-only sheet, choose
**Check character approval → Request approval**. The owner and current
Characters co-GMs can read pending requests, including those made before
their appointment. Co-GMs cannot approve their own characters. Authors can
withdraw a request even when the World is archived.

Approval covers one version. A changed card needs a new review for a new
assignment. The author or a reviewer can retire an approved character.
Reviewers can reinstate that version. Turning approval off clears requests
and decisions. Existing casts, bylines and card visibility stay the same.
Borrowing an NPC still requires current approval.

**Public links.** In a public post, use **Link a name** (Ctrl+K or ⌘K) to
find a player or character, or **Insert link** to find Lore or a scene.
Some editors label the first control **Mention**. Inserting a link never
sends an alert. The picker searches Motet, not Bluesky. It also works in
Lore and public character prose. Outside a World it offers only players
and characters. Posts with links use a formatted preview instead of the
separate Typst preview.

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
a hosted World or enter its DID. If you accept, current and future members
can see your account ID (DID) on the roster. Accepting does not open a scene.
The owner can manage invitations, edit the character sheet template and
choose a theme.

- **Overview.** All current members see the World’s name, description,
  language, genre, tags, game system, pace, post length, rules, content
  limits and theme. This includes future edits. Only the owner can manage
  these settings. There is no public theme library or version history here.
- **Lore.** Search titles and text, then follow links between pages. Use
  **Back to last page** or **Back to results** to return without leaving
  the World. Motet checks access again before showing the page or results.
  The owner and Lore co-GMs can preview and edit. To share the version
  you are saving, select **Keep this new version in history after the
  next edit**. **Version history** shows members up to eight shared versions,
  one at a time. Editors can restore one as a new edit. Deleting the page
  also removes its history. No public links or suggestions.
- **Characters.** Filter a page by name or player DID. Create, edit or remove
  your own characters. The owner can also remove characters. To add a
  portrait, choose a JPEG or PNG and describe it. The editor crops the
  centre to 3:4. The portrait stays on the members-only sheet, not on a
  public card, profile or search result.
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

### Making a public World members-only

This permanent change is off by default. It requires members-only play and
[separate setup on both hosts](architecture/overview.md#changing-a-public-world-to-members-only).
Seeing the controls does not mean the World is eligible.

1. Resolve invitations and applications. Players must finish or discard
   character drafts saved from applications. In invited play, everyone
   including the owner needs an active account on the configured host.
2. Each ordinary member chooses **Members → Check roster sharing → Allow
   roster sharing**. Current and future members will see everyone’s account
   ID. You can keep playing publicly without agreeing. You can withdraw
   permission until the owner starts the change.
3. In an unarchived World, the owner chooses **Manage → Make members-only →
   Check eligibility**. Before confirming, read the warning:

   > Anyone can still download records you and your players have already made
   > public from ATProto endpoints, including those Motet operates. Copies
   > cannot be recalled. Public posts already sent may still appear.

4. To proceed, acknowledge the warning and choose **Make permanently
   members-only**. If the reply is lost, choose **Check status**. Use
   **Continue change** to finish the same operation. Old scenes may still be
   public while posts finish publishing. Wait for **This World is now
   members-only**.

The World keeps its identity and current members. Co-GM duties, reviewer
appointments, Away status, character approvals and session RSVPs reset.
The old profile and settings stay public. Future changes are members-only.

Motet hides the old scenes and posts from nonmembers. In `/play/continue`,
current members can choose **Overview → Browse earlier scenes** to read
available admitted posts without images. This history is read-only. Start
new private scenes without carrying over old casts, permissions or drafts.

## Scenes

| Design views                                       | Working path                                                                                                                                                       | Missing or narrower than designed                                                                        |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------- |
| Play, PhonePlay                                    | `/play`: public scenes grouped by location with cast and assignment counts. Filter by location, arc or Closed. Signed in, use Yours (cast) or Saved (this device). | Counts and filters cover the loaded page. No filters for turns or joinable scenes.                       |
| NewScene                                           | `/play/new`: title, cast including opener, In order or Free. Optional location, arc and assignments. Review and send an optional opening post separately.          | No invitations to join the World from the cast editor or per-scene audience picker.                      |
| Scene, SceneReading, PhoneScene                    | `/play/[scene]`: lanes, focus, cast, turns, bylines, paging, reply links, records, save place, copy link and download visible posts on this page.                  | Mark unread moves the browser bookmark. No automatic visit history or timed alerts. Notes are per World. |
| SceneWriting, PhoneWriting                         | Public composer: speaker, lane, reply or quote, formatting, links, word count, preview, drafts, images, mentions, NPCs and rolls.                                  | Drafts omit images, mentions, borrowed NPCs and requested rolls.                                         |
| PostStates                                         | Sending, pending, refused and admitted status, safety folds, text corrections, earlier versions and exact author deletion.                                         | No GM removal or full event timeline. A refused public submission can still exist on the author’s PDS.   |
| SceneHollow, SceneKepler, SceneLedger, PhoneHollow | The same reader uses the World’s saved preset, colours and typography subject to reader preferences.                                                               | No uploaded World backgrounds. Example Worlds are not working routes.                                    |

**Cast.** Choose characters first or add players directly. Adding a character
includes the player. Removing the character keeps the player; removing the
player drops all their assignments. Casting does not grant membership.

Unless you’re borrowing an NPC, use one of your assigned characters for
each in-character post. If you have no assignments, you can narrate or, in
public scenes, choose a card of your own. Out-of-character posts always use
your player identity. If assigned cards are unavailable, ask for a cast change.

**NPCs and roll requests.** In an open scene of either kind, choose **NPCs
and roll requests**. The World must not be archived.

- Only the owner can lend one of their own approved characters to a cast
  player. With character approval on, choose **Assign NPC**. Each player
  can borrow one NPC per scene. Each NPC can have only one borrower there.
  Choose **Use NPC** for an in-character post. You remain the author.
- The owner or a Scenes co-GM can choose a cast player and **Request roll**.
  The player can **Decline request**, post without answering or choose
  **Use roll** instead of their own dice. The request itself rolls nothing.
  The first admitted answer uses it up.

Neither action grants posting rights or changes turn order.

**Typing dice.** Choose **Type dice** for your post or **Type requested
dice** for a roll request. Check the preview: `d6 + d6 - 1` becomes `2d6-1`.
You can use `d%` for a hundred-sided die but cannot mix sizes. **Apply dice**
or Enter sets the numbers without posting, requesting or rolling. The roll
happens when the World admits the post.

**Public scenes.** Archived locations and arcs still work as filters.
Only active selections carry over from Play to **Open scene**. Opening
publishes the scene, cast and assignments, not the opening text. The author
reviews the speaker and sends the post separately. A failed post does not
cancel the scene. The reader shows the scene without waiting for permission
to edit it. The cast links available characters to their public cards.

When opening or editing a public scene, choose **World characters** or
**My characters**. Only the owner can **Choose from members** to see ordinary
members not yet in the cast. A Scenes co-GM can open scenes and edit casts
without this list. Manual entry by handle or DID still works. Hiding the tab
clears the member list. Saving publishes the selected DIDs and character
references.

**Moving a public scene.** If you can edit the cast and the host supports
moves, choose **Scene controls → Move scene**. Change or clear the location,
story arc or both. You can keep an archived choice but cannot pick it as a
new destination. Choose **Save scene changes**. Moving alone keeps the cast,
turn deadline, NPC loans and roll requests. Changing players or assignments
also ends the loans and requests. If the reply is lost, use **Retry scene
change** for the same move.

**Writing public posts.** **Reply** records the version you answered.
**Quote** also copies an excerpt into your post. Removing the reply link
or deleting the original does not remove that copy.

On supporting World hosts, the public composer also offers:

- **Attach images**: choose up to four JPEG or PNG files and describe each one.
  Motet converts them to JPEGs. Sign in to view the images in the reader.
  A missing image does not hide the text.
- **Mention players**: choose up to eight other cast members. A mention
  can highlight the post in their Inbox if they opted in. It cannot
  override their notification or safety settings.

The text, images, descriptions and mentions can become public on your
account even if the World refuses the post. **Save draft** keeps a copy
in this browser after sign-out. It leaves out images, mentions, NPCs and
requested rolls. Check those choices again after leaving the tab. If a send
is uncertain, check the scene before trying again. Don’t start a different
post to retry the first one.

**Corrections and versions.** Where supported, choose **Edit post → Publish
edit** on your own public post while you can still post in that scene.
Only the text changes. A correction keeps the place, speaker, lane, reply,
mentions, images and original roll. It neither takes another turn nor
sends a new alert. If the result is uncertain, **Retry edit** sends the
same change. Leaving the page loses that retry. Save other drafts before
reloading to see an accepted edit.

Sign in and choose **Earlier versions** to compare earlier admitted text
with the post on the page, one version at a time. On a reply, **Version
replied to** shows the text it answered, not a later edit. Missing,
withdrawn or filtered versions may be unavailable. Revealing a muted post
does not enable these comparisons, images or quoting.

**Suggested turns.** Choose **In order** to arrange the cast and ask for a
post within 3, 7 or 14 days. In either kind of World, check the scene for
whose turn it is and when a post is due. That player can pass or advance
the turn with a new, admitted in-character post. The owner can assign it to
an eligible player. Co-GMs with permission to edit the cast can also
assign turns. A late turn never passes by itself. Players can still post
out of turn. **Free** scenes and older scenes without an order have
no turns.

**Members-only scenes.** At `/play/continue`, the owner and Scenes co-GMs
can choose **Check access to open scenes**. A co-GM needs their own
[approval for that World](adr/0041-player-scene-consent.md), not the
owner’s sign-in. If prompted, approve at your account host and return to
the World. Choose **Open a scene**, set the cast and review before opening.

A directory label is optional and visible to all World members. Motet never
fills it from the title. **Choose characters** uses only this World’s
private directory.

The owner and co-GMs with Scenes duties can use **Manage scene** to change
the cast, assignments or order. The opener stays in the cast. Old bylines
keep the original names after changes or removal. **Close scene** stops
posting, not reading. Changing a closed cast does not resume play. Choose
**Reopen scene** separately.

At `/play/continue`, approve the scene list separately from reading a scene.
If a scene is missing from **Shared scenes**, choose **Browse all scenes**.
A short code distinguishes scenes with the same label or no label. It is not
a link. Filter the current page by label or code. **Previous scenes** and
**More scenes** each fetch a page and apply the same filter. Choosing a scene,
approving access and reloading do not open it. Choose **View scene** to start
on the first page. **Continue from saved place** checks your mark for this
scene and opens the page after it. If you have no mark, it opens the first
page.

Use **Focus** or filter by lane. Posts stay closed until safety settings
load. Mutes apply to both source and formatted text. **Find on this page**
searches visible, unmuted posts and bylines in the selected lanes, not
other pages or scenes.

**Report account** targets the player who wrote the post, even when they
borrowed an NPC. Choose a reason, confirm **Send only to Motet moderation**
and select **Send report**. Motet gets both account IDs, the reason and any
note. It attaches no post, scene or World details. Don’t paste private text.
Deleting a post or World doesn’t delete the report. If delivery is uncertain,
check **Your reports** in Settings or choose **Retry report**.

Show both lanes and choose **Mark as read** to save progress through the
last place on the page. Your furthest mark follows your account across
devices. Reading alone never moves it. The next private activity check uses
this mark. It does not change public Inbox counts or send reminders.

Approve posting separately. Use **Quote** on a visible, unmuted post to
add a short excerpt above your draft without linking to the post. Check the
preview before sending. Private links stay inactive. There are no private
post attachments, mention alerts, post edits or version comparisons.
Reloading loses unsaved changes.

**Writing with references.** While composing, open **Sheets** or **Lore**.
In a public scene you can insert a reference link. In a members-only scene
you can insert a name, not a public link. Quoting copies text into your
post. Neither action publishes it.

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
