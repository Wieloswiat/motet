# Only this init container can see both the raw archive keys and the volume.
set -euo pipefail
umask 077
cd "$1"
test -d "$2/weed"
fingerprint=$(cat master.raw namespace.raw archive.json s3.json | sha256sum)
expected=$(cat "$2/binding")
if [ "${fingerprint%% *}" != "$expected" ]; then
  echo 'Protected archive credentials do not match the retained volume.' >&2
  exit 1
fi

# Kubernetes can add group-read bits to Secret mounts for fsGroup.
for file in master.raw namespace.raw archive.json; do
  cat "$file" > "$3/$file"
  chmod 0600 "$3/$file"
done
