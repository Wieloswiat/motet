# The Postgres image sources this file when it initializes an empty volume.
(
  set -eu
  MOTET_PASSWORD=$(cat /run/db-roles/motet)
  TAP_PASSWORD=$(cat /run/db-roles/tap)
  export MOTET_PASSWORD TAP_PASSWORD
  psql --no-psqlrc --username postgres --dbname postgres --set ON_ERROR_STOP=1 <<'SQL'
\getenv motet_password MOTET_PASSWORD
\getenv tap_password TAP_PASSWORD
CREATE ROLE motet LOGIN PASSWORD :'motet_password';
CREATE ROLE tap LOGIN PASSWORD :'tap_password';
CREATE DATABASE motet OWNER motet;
CREATE DATABASE tap OWNER tap;
REVOKE CONNECT ON DATABASE motet, tap, postgres, template1, paradedb FROM PUBLIC;
SQL
)
