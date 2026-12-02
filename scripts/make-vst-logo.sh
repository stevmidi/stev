#!/bin/zsh
# Rasterises the VST Compatible logo for the About tab: both SVG variants in
# docs/images/vst/, at 1x and 2x, to raw unpremultiplied RGBA beside them
# (<name>@1x.rgba, <name>@2x.rgba), which the app loads with include_bytes!.
# egui can't draw SVG without pulling in resvg's tree, so this runs by hand,
# once, and its output is committed (docs/archive/330-macos-app.md, decision 7).
#
#   scripts/make-vst-logo.sh
#
# Needs resvg (cargo install resvg) and python3, which turns resvg's PNGs into
# raw pixels (scripts/png_to_rgba.py). The height is in points; the width
# follows the logo's aspect, and the app reads it back from each file's
# length, so keep HEIGHT in step with VST_LOGO_HEIGHT in src/view/display/settings/about_tab.rs.
set -euo pipefail

repo=${0:A:h:h}
dir=$repo/docs/images/vst
height=48

command -v resvg >/dev/null || { echo "needs resvg (cargo install resvg)" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf $work' EXIT

for svg in $dir/*.svg; do
  name=${svg:t:r}
  for scale in 1 2; do
    png=$work/$name@${scale}x.png
    resvg -h $((height * scale)) $svg $png
    python3 -I $repo/scripts/png_to_rgba.py $png $dir/$name@${scale}x.rgba
  done
done
