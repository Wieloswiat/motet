# The private master is local to this pod and needs no S3 admin credentials.
set -eu
weed_shell() {
  printf '%s\n' "$1" | weed shell -master=127.0.0.1:9333
}

for bucket in motet-archive motet-tenor; do
  for attempt in $(seq 1 60); do
    if weed_shell 's3.bucket.list' 2>/dev/null | grep -Eq "^[[:space:]]+${bucket}[[:space:]]"; then
      break
    fi
    if [ "$attempt" -eq 60 ]; then
      echo "Could not initialize SeaweedFS bucket $bucket" >&2
      exit 1
    fi
    weed_shell "s3.bucket.create -name $bucket" >/dev/null 2>&1 || true
    sleep 2
  done
done
