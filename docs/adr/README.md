# Architecture decision records

These records explain what we chose and why. Each has a status:

- **Proposed:** not approved yet.
- **Accepted:** the agreed decision.
- **Provisional:** a working choice we expect to revisit.
- **Superseded:** replaced by a later decision, linked from the record.

Use a new record to change an accepted decision, and link it from the old one.
Wording can be clarified in place, but must preserve the original decision, its
status and the reasons for it. Explain technical terms where they are needed;
prefer concrete actions and examples to new jargon.

| ADR                                             | Decision                                                              | Status                                                             |
| ----------------------------------------------- | --------------------------------------------------------------------- | ------------------------------------------------------------------ |
| [0001](0001-licence.md)                         | License Motet under MIT                                               | Accepted                                                           |
| [0002](0002-nix-and-devenv.md)                  | Use Nix and devenv for builds, tools and local services               | Accepted; shell entry point superseded in part by 0025             |
| [0003](0003-workspace-layout.md)                | Keep Rust and web packages in one repository                          | Accepted                                                           |
| [0004](0004-atproto-crates.md)                  | Use atproto-crates for protocol support                               | Accepted; crates.io half superseded by 0013                        |
| [0005](0005-testing.md)                         | Test system behavior with property, integration and acceptance tests  | Accepted; retry result superseded by 0011                          |
| [0006](0006-storage.md)                         | Store durable logs in object storage; use SeaweedFS locally           | Accepted; SlateDB added by 0014                                    |
| [0007](0007-projections.md)                     | Rebuild PostgreSQL views from the archive                             | Accepted                                                           |
| [0008](0008-rendering.md)                       | Render Typst in a separate, restricted process                        | Accepted; output roadmap superseded by 0027                        |
| [0009](0009-web-stack.md)                       | Use SvelteKit, Panda CSS and Ark UI                                   | Provisional; design package amended by 0012                        |
| [0010](0010-lexicon-codegen.md)                 | Generate Rust and TypeScript types from lexicons                      | Accepted                                                           |
| [0011](0011-flaky-tests-fail.md)                | Fail CI even when a test passes on retry                              | Accepted                                                           |
| [0012](0012-design-system-and-demo-screens.md)  | Keep the exported design system and demo screens                      | Provisional; demo routes and data superseded by 0020               |
| [0013](0013-tenor-hosts-worlds.md)              | Host World accounts on the tenor                                      | Accepted; World sessions and tenor OAuth server superseded by 0018 |
| [0014](0014-tenor-state-in-slatedb.md)          | Use SlateDB with its own write-ahead log disabled                     | Accepted                                                           |
| [0015](0015-opensocial-group.md)                | Use a pinned version of opensocial.group                              | Provisional; OAuth superseded by 0018, applications by 0031        |
| [0016](0016-local-atproto-network.md)           | Run the atproto network locally                                       | Accepted; PDS/patch by 0017; HTTP endpoints by 0019                |
| [0017](0017-rust-pds-local-network.md)          | Use the Rust PDS locally; defer testing the reference PDS             | Accepted; HTTP endpoints superseded by 0019                        |
| [0018](0018-world-service-auth.md)              | Authorize World actions with the acting member’s service token        | Accepted; bearer-token assumptions narrowed by 0021                |
| [0019](0019-local-tls-for-oauth.md)             | Use HTTPS for local OAuth                                             | Accepted                                                           |
| [0020](0020-appview-backed-web-screens.md)      | Load World and scene pages from the AppView                           | Accepted; demo routes and data supersede 0012                      |
| [0021](0021-single-use-member-tokens.md)        | Allow each member service token to be used once                       | Accepted; retry rule narrowed by 0031                              |
| [0022](0022-private-space-ingestion.md)         | Read private Spaces and check each reader’s access                    | Proposed; would supersede part of 0018                             |
| [0023](0023-kani-proofs.md)                     | Run non-blocking Kani proofs on small pure functions                  | Accepted                                                           |
| [0024](0024-durable-dice.md)                    | Seal a random seed at acceptance and publish signed dice results      | Proposed                                                           |
| [0025](0025-native-devenv.md)                   | Use native devenv for the shell and the flake for builds              | Accepted; supersedes shell clause of 0002                          |
| [0026](0026-request-driven-tenor.md)            | Drive the tenor from client requests and Space notifications, no Tap  | Accepted                                                           |
| [0027](0027-typst-rendering.md)                 | Compile Typst on the server into sanitized HTML and vector artifacts  | Accepted; supersedes output roadmap of 0008                        |
| [0028](0028-atmosphere-groups-beta.md)          | Read public Atmosphere Groups metadata without changing hosted Worlds | Accepted for public reads                                          |
| [0029](0029-player-portal.md)                   | Style the hosted player account pages in the Rust PDS                 | Accepted; extends 0017 for presentation only                       |
| [0030](0030-reserved-handles.md)                | Check reserved player handles on rename                               | Accepted; extends 0017 and 0029                                    |
| [0031](0031-world-settings-and-applications.md) | Publish World settings without publishing applications                | Accepted; amends 0015 and 0021; reviewer limit superseded by 0032  |
| [0032](0032-application-reviewers.md)           | Let applicants share a submission with appointed reviewers            | Accepted; supersedes the owner-only review rule in 0031            |
| [0033](0033-inbox-reminders.md)                 | Send Inbox reminders only with separate consent                       | Accepted                                                           |
| [0034](0034-deleting-worlds.md)                 | Delete Worlds from their host                                         | Accepted; log and archive copies remain                            |
| [0035](0035-saved-themes.md)                    | Keep saved themes in the player's repo                                | Accepted                                                           |
| [0036](0036-characters-and-casting.md)          | Keep character drafts, listings and scene roles separate              | Accepted; amends 0021, 0031; superseded in part by 0039, 0042      |
| [0037](0037-members-only-play.md)               | Keep members-only play out of public records                          | Accepted                                                           |
| [0038](0038-visibility-change.md)               | Make a public World members-only without rewriting its history        | Proposed                                                           |
| [0039](0039-january-tables.md)                  | Share the work of running a World without sharing every record        | Provisional; amends 0036 and 0037; superseded in part by 0042      |
| [0040](0040-post-changes.md)                    | Keep a post’s place and show the version a reply answered             | Proposed; extended by 0042                                         |
| [0041](0041-player-scene-consent.md)            | Ask to open scenes in one World at a time                             | Provisional; extends 0017 and 0029                                 |
| [0042](0042-table-consent.md)                   | Let players choose automatic activity, portraits and borrowed roles   | Provisional; amends 0036 and 0039; extends 0040                    |
| [0043](0043-scene-actions.md)                   | Move public scenes, return to private play and report accounts        | Provisional; extends 0039 and 0042                                 |
