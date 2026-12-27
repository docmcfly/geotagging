#!/bin/sh
# Generate and compile the translations (for development; Meson will take over later).
#   1. Extract the strings from the code   -> po/geotagging.pot
#   2. Update the existing .po files (new strings appear empty)
#   3. Compile .po to .mo                  -> po/locale/<lang>/LC_MESSAGES/geotagging.mo
set -e
cd "$(dirname "$0")/.."

# `tr`, `tr_f`: one string; `ntr`, `ntr_f`: singular and plural (arguments 1 and 2).
xgettext --language=C --from-code=UTF-8 --no-wrap --sort-by-file \
  --package-name=geotagging \
  -ktr -ktr_f -kntr:1,2 -kntr_f:1,2 \
  --files-from=po/POTFILES.in -o po/geotagging.pot

for lang in $(grep -v '^#' po/LINGUAS); do
  if [ -f "po/$lang.po" ]; then
    msgmerge --quiet --update --no-wrap --backup=none "po/$lang.po" po/geotagging.pot
  else
    msginit --no-translator --no-wrap --locale="$lang" -i po/geotagging.pot -o "po/$lang.po"
  fi
  mkdir -p "po/locale/$lang/LC_MESSAGES"
  msgfmt --check "po/$lang.po" -o "po/locale/$lang/LC_MESSAGES/geotagging.mo"
  echo "$lang: $(msgfmt --statistics "po/$lang.po" -o /dev/null 2>&1)"
done
