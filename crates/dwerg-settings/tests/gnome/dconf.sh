#!/bin/sh
# A `dconf` that keeps its keys as files: the user's in `store`, the system's in `site`, the locked ones as lines in
# `locks`. Each run is a line in `log`.
here=$(dirname "$0")
echo "$*" >>"$here/log"
mkdir -p "$here/store$2" "$here/site$2"
touch "$here/locks"
case $1 in
dump)
    (cd "$here/store$2" && find . -type f; cd "$here/site$2" && find . -type f) | sort -u | while read -r file; do
        from=$here/store$2$file
        [ -f "$from" ] && ! grep -qx "$2${file#./}" "$here/locks" || from=$here/site$2$file
        folder=${file%/*}
        printf '[%s]\n%s=%s\n\n' "${folder#./}" "${file##*/}" "$(cat "$from")"
    done ;;
read)
    rmdir "$here/store$2" "$here/site$2" 2>/dev/null
    [ ! -f "$here/site$3" ] || cat "$here/site$3" ;;
list-locks) cat "$here/locks" ;;
load)
    cat >"$here/new"
    folder=
    while IFS= read -r line; do
        case $line in
        "["*) folder=${line#?}; folder=${folder%?} ;;
        *=*) ! grep -qx "$2$folder/${line%%=*}" "$here/locks" || { echo "a key is not writable" >&2; exit 1; } ;;
        esac
    done <"$here/new"
    cd "$here/store$2"
    while IFS= read -r line; do
        case $line in
        "["*) folder=${line#?}; folder=${folder%?}; mkdir -p "$folder" ;;
        *=*) printf '%s' "${line#*=}" >"$folder/${line%%=*}" ;;
        esac
    done <"$here/new" ;;
reset) rmdir "$here/store$2" "$here/site$2" 2>/dev/null; rm -f "$here/store$2" ;;
*) exit 1 ;;
esac
