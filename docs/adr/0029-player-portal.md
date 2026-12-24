# 0029. Style the hosted player account pages in the Rust PDS

Status: Accepted. Extends the patch scope of [0017](0017-rust-pds-local-network.md)
for presentation only. The network and origin rules in
[0019](0019-local-tls-for-oauth.md) still apply. The separate handle check
is covered by [0030](0030-reserved-handles.md).

## Context

Players leave the web app to create an account, sign in and review access.
The Rust PDS serves these pages. It also decides which handle suffix to add
when someone enters a short name. The local and hosted suffixes differ.

## Decision

Apply a small patch and stylesheet in `nix/pkgs/pds-rs.nix`. Use the same
package for development and deployment. The PDS embeds its own stylesheet;
do not load assets from Motet or rewrite responses at the proxy.

Show the PDS's single configured suffix beside the handle field and include
it in the field's accessible description. Keep the upstream instructions if
the PDS serves several suffixes or none. Leave validation, account creation,
passwords, mail, OAuth, permission details and security headers upstream.

## Consequences

Review the templates and CSS in `nix/patches/player-portal.*` when updating
the PDS pin. Check direct and email-link signup, sign-in, reset and consent
on a narrow screen as well as a desktop. The portal uses Motet's default
light and dark colours, not the current World's theme.
