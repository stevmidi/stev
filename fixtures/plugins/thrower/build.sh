#!/bin/sh
# Builds Thrower.vst3 and Thrower.clap (both architectures, signed for local
# use) into target/thrower/. --install copies them to
# ~/Library/Audio/Plug-Ins/VST3/ and CLAP/; --check runs the VST3 smoke
# loader once per throw stage. See README.md.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
out="$root/target/thrower"
bundle="$out/Thrower.vst3"
clap="$out/Thrower.clap"

# build_bundle <bundle> <source> <bundle id>: compiles <source> into the
# bundle's Contents/MacOS/Thrower and signs it.
build_bundle() {
    rm -rf "$1"
    mkdir -p "$1/Contents/MacOS"
    sed "s/com.stevmidi.test.thrower/$3/" "$here/Info.plist" > "$1/Contents/Info.plist"
    printf 'BNDL????' > "$1/Contents/PkgInfo"
    clang++ -std=c++17 -O1 -Wall -Werror -bundle -fvisibility=hidden \
        -arch arm64 -arch x86_64 \
        "$here/$2" -o "$1/Contents/MacOS/Thrower"
    codesign -s - --force "$1"
    echo "built $1"
}

# install_bundle <bundle> <Plug-Ins folder>
install_bundle() {
    dest="$HOME/Library/Audio/Plug-Ins/$2"
    mkdir -p "$dest"
    rm -rf "$dest/$(basename "$1")"
    cp -R "$1" "$dest/"
    echo "installed $dest/$(basename "$1")"
}

build_bundle "$bundle" thrower.cpp com.stevmidi.test.thrower
build_bundle "$clap" thrower_clap.cpp com.stevmidi.test.thrower-clap

for arg in "$@"; do
    case "$arg" in
    --check)
        clang++ -std=c++17 -Wall -Werror "$here/check.cpp" -o "$out/check"
        for stage in "" entry factory create; do
            echo "--- STEV_THROW_AT=$stage"
            STEV_THROW_AT=$stage "$out/check" "$bundle/Contents/MacOS/Thrower" 2>&1
        done
        ;;
    --install)
        install_bundle "$bundle" VST3
        install_bundle "$clap" CLAP
        ;;
    *)
        echo "unknown option: $arg" >&2
        exit 2
        ;;
    esac
done
