#!/bin/zsh
# Rasterises Stev's logo, the robin (site/images/logo.svg), for the About tab:
# at 1x and 2x, to raw unpremultiplied RGBA in assets/logo/ (stev@1x.rgba,
# stev@2x.rgba), which the app loads with include_bytes!. One variant serves
# both themes: the background is transparent and the grey lines read on
# dark and light alike. Run by hand when the logo changes and commit the
# result, as scripts/make-vst-logo.sh is.
#
#   scripts/make-stev-logo.sh
#
# Needs resvg (cargo install resvg) and python3 (scripts/png_to_rgba.py). The
# logo is square; keep SIZE in step with STEV_LOGO_SIZE in
# src/view/display/settings/about_tab.rs.
set -euo pipefail

repo=${0:A:h:h}
src=$repo/site/images/logo.svg
dir=$repo/assets/logo
size=64

command -v resvg >/dev/null || { echo "needs resvg (cargo install resvg)" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf $work' EXIT
mkdir -p $dir

for scale in 1 2; do
  png=$work/stev@${scale}x.png
  resvg -w $((size * scale)) -h $((size * scale)) $src $png
  python3 -I $repo/scripts/png_to_rgba.py $png $dir/stev@${scale}x.rgba
done
