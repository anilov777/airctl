#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
voice=${1:-tiny}
case "$voice" in tiny|base) ;; *) echo "Choose tiny or base" >&2; exit 1 ;; esac
mkdir -p models
tmp=$(mktemp -d models/.download.XXXXXX)
trap 'rm -rf "$tmp"' EXIT

fetch() {
    local path=$1 hash=$2 url=$3
    if [[ -f $path && $(shasum -a 256 "$path" | cut -d' ' -f1) == "$hash" ]]; then return; fi
    echo "Downloading ${path##*/}"
    curl -fLsS --retry 3 --proto '=https' -o "$tmp/download" "$url"
    echo "$hash  $tmp/download" | shasum -a 256 -c -
    mv "$tmp/download" "$path"
}
while read -r sha url; do
    name=${url##*/}
    if [[ $name == *.bin && $name != "ggml-$voice.en.bin" ]]; then continue; fi
    fetch "models/$name" "$sha" "$url"
done < scripts/models.txt
runtime=onnxruntime-osx-universal2-1.23.2
fetch "$tmp/mac.tgz" 49ae8e3a66ccb18d98ad3fe7f5906b6d7887df8a5edd40f49eb2b14e20885809 \
    "https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/$runtime.tgz"
tar -xzf "$tmp/mac.tgz" -C "$tmp" "./$runtime/lib/libonnxruntime.1.23.2.dylib"
mv "$tmp/$runtime/lib/libonnxruntime.1.23.2.dylib" models/libonnxruntime.dylib
echo "Ready in $PWD/models"
