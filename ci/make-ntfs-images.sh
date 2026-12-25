#!/usr/bin/env bash
# Makes small NTFS images for crates/hawk-scan/tests/mft_real_images.rs, with the tools of
# ntfs-3g and without root rights. Nothing is mounted and nothing is installed.
#
#   ci/make-ntfs-images.sh OUT_DIR
#   SPACEHAWK_NTFS_IMAGES=OUT_DIR cargo test --locked -p hawk-scan --test mft_real_images
#
# For every image NAME.img it writes:
#   NAME.ls      output of ntfsls: the names in the root folder
#   NAME.info    output of ntfsinfo -m: geometry and free clusters
#   NAME.files   one line per file: logical size, allocated size, name (tab separated).
#                The logical size is that of the file copied in; the allocated size is the
#                sum over the non-resident $DATA attributes in the output of ntfsinfo -F.
# The .files list is written last, so that a file without one marks an unfinished image.
set -euo pipefail
export LC_ALL=C.UTF-8
# mkntfs and ntfscp are in sbin, which is not in the PATH of every user.
PATH="$PATH:/usr/sbin:/sbin"

if [[ $# -ne 1 ]]; then
  echo "usage: $0 OUT_DIR" >&2
  exit 2
fi
missing=()
for tool in mkntfs ntfscp ntfsls ntfsinfo; do
  command -v "$tool" >/dev/null || missing+=("$tool")
done
if [[ ${#missing[@]} -gt 0 ]]; then
  echo "$0: missing: ${missing[*]}" >&2
  echo "These tools are in the package ntfs-3g. This script does not install anything." >&2
  exit 3
fi

out=$1
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Repeats a line until the file has the given size.
content() { # SIZE FILE
  { yes "spacehawk test data" || true; } | head -c "$1" > "$2"
}

# The allocated bytes of all $DATA attributes, from the text of ntfsinfo -F.
allocated_of() { # IMAGE NAME
  ntfsinfo -F "/$2" "$1" | awk '
    /^Dumping attribute/ { data = ($3 == "$DATA"); stored = 0 }
    data && /Resident:/ { stored = ($2 == "No") }
    data && stored && /Allocated size:/ { sum += $3 }
    END { printf "%d", sum }'
}

make_image() { # NAME MEGABYTES SECTOR CLUSTER FILES
  local name=$1 megabytes=$2 sector=$3 cluster=$4 files=$5
  local image="$out/$name.img" list="$work/$name.files" size allocated file number
  echo "== $name: $megabytes MiB, sectors of $sector, clusters of $cluster"
  rm -f "$out/$name".{img,ls,info,files}
  truncate -s "${megabytes}M" "$image"
  mkntfs -F -Q -q -s "$sector" -c "$cluster" -L "$name" "$image"
  : > "$list"

  add() { # SIZE NAME
    content "$1" "$work/source"
    ntfscp -q "$image" "$work/source" "$2"
    printf '%s\t%s\n' "$1" "$2" >> "$work/$name.sizes"
  }
  : > "$work/$name.sizes"
  add 0 empty.txt
  add 100 resident.txt
  add 5000 small.bin
  add 1000003 large.bin
  add 70000 "한글 이름.txt"
  add 4096 "one cluster.dat"
  # Enough files to make the MFT and the index of the root folder grow.
  for ((number = 0; number < files; number++)); do
    add $((number * 37 % 20000)) "file-$number.dat"
  done
  # An alternate data stream.
  content 9000 "$work/source"
  ntfscp -q -N extra "$image" "$work/source" small.bin

  ntfsls "$image" > "$out/$name.ls"
  ntfsinfo -m "$image" > "$out/$name.info"
  while IFS=$'\t' read -r size file; do
    allocated=$(allocated_of "$image" "$file")
    # A file record has at most 4096 bytes here, so larger files must have clusters.
    if (( size > 4096 && allocated < size )); then
      echo "$0: cannot make sense of the ntfsinfo output for '$file':" >&2
      ntfsinfo -F "/$file" "$image" >&2
      exit 1
    fi
    printf '%s\t%s\t%s\n' "$size" "$allocated" "$file" >> "$list"
  done < "$work/$name.sizes"
  mv "$list" "$out/$name.files"
}

make_image plain 16 512 4096 200
make_image tiny-clusters 16 512 512 50
make_image large-clusters 64 512 65536 50
make_image native-4k 32 4096 4096 50
echo "images written to $out"
