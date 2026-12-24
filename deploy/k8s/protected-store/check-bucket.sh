# A missing bucket on a previously initialized volume is a recovery incident.
set -eu
cd "$1"
nc -z -w 1 127.0.0.1 "$2"
buckets=$(echo s3.bucket.list | weed shell -master="127.0.0.1:$3" 2>/dev/null)
if echo "$buckets" | grep -Eq '^[[:space:]]+motet-protected[[:space:]]'; then
  if [ -f first-install ]; then
    test ! -e initialized
    mv first-install initialized
  fi
  test -f initialized
  exit 0
fi
if [ -f first-install ] && [ ! -e initialized ]; then
  echo 's3.bucket.create -name motet-protected' | weed shell -master="127.0.0.1:$3" >/dev/null
fi
# Require the next probe to observe the bucket, not just a successful command.
exit 1
