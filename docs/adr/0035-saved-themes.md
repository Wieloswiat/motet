# 0035. Keep saved themes in the player's repo

Status: Accepted.

A World has one theme, copied into its settings. An owner who edits a starting
theme gets a copy, but had nowhere to keep it for another World.

Save named themes as `at.motet.pilot.theme` records in the player's own repo,
like characters. They belong to the player, move with the account and need no
Motet database. The cost is that they are public. World themes already are,
and the editor says so before the first save.

A World keeps its own copy. Editing or deleting a saved theme never changes a
World, and a World's GMs need no access to the owner's repo.

`saveTheme` creates a record or replaces the exact version the player saw.
Listing and deleting use `accountRecords` and `removeAccountRecord`. The
AppView does not index themes: there is no public theme directory.

The OAuth permission for this collection is optional. Older sessions keep
working and renew when they first save a theme.
