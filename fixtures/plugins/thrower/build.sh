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

rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS"
cp "$here/Info.plist" "$bundle/Contents/"
printf 'BNDL????' > "$bundle/Contents/PkgInfo"
clang++ -std=c++17 -O1 -Wall -Werror -bundle -fvisibility=hidden \
    -arch arm64 -arch x86_64 \
    "$here/thrower.cpp" -o "$bundle/Contents/MacOS/Thrower"
codesign -s - --force "$bundle"
echo "built $bundle"

clap="$out/Thrower.clap"
rm -rf "$clap"
mkdir -p "$clap/Contents/MacOS"
sed 's/com.stevmidi.test.thrower/com.stevmidi.test.thrower-clap/' "$here/Info.plist" \
    > "$clap/Contents/Info.plist"
printf 'BNDL????' > "$clap/Contents/PkgInfo"
clang++ -std=c++17 -O1 -Wall -Werror -bundle -fvisibility=hidden \
    -arch arm64 -arch x86_64 \
    "$here/thrower_clap.cpp" -o "$clap/Contents/MacOS/Thrower"
codesign -s - --force "$clap"
echo "built $clap"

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
        dest="$HOME/Library/Audio/Plug-Ins/VST3"
        mkdir -p "$dest"
        rm -rf "$dest/Thrower.vst3"
        cp -R "$bundle" "$dest/"
        echo "installed $dest/Thrower.vst3"
        dest="$HOME/Library/Audio/Plug-Ins/CLAP"
        mkdir -p "$dest"
        rm -rf "$dest/Thrower.clap"
        cp -R "$clap" "$dest/"
        echo "installed $dest/Thrower.clap"
        ;;
    *)
        echo "unknown option: $arg" >&2
        exit 2
        ;;
    esac
done
