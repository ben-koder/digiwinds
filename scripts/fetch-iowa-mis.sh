#!/usr/bin/env bash
# Download University of Iowa MIS reference recordings (pre-2012 set: anechoic, 16-bit/44.1 kHz,
# note-by-note chromatic scales at pp / mf / ff). "Freely available ... may be downloaded and
# used for any projects, without restrictions": https://theremin.music.uiowa.edu/MIS.html
#
#   scripts/fetch-iowa-mis.sh [set...]   (alto-sax clarinet flute trumpet soprano-sax oboe bassoon
#                                         bass-clarinet trombone horn tuba, and *-vib sets; default: all)
#
# Files land in Reference/iowa-mis/<instrument>/ and are skipped if already present.
set -euo pipefail

BASE="https://theremin.music.uiowa.edu"
ROOT="$(cd "$(dirname "$0")/.." && pwd)/Reference/iowa-mis"

# instrument | index page | file-name filter (non-vibrato, where the set has both)
SETS="
alto-sax|MISaltosaxophone.html|AltoSax\.NoVib\.(pp|mf|ff)\.
clarinet|MISBbclarinet.html|BbClar\.(pp|mf|ff)\.
flute|MISflute.html|Flute\.nonvib\.(pp|mf|ff)\.
trumpet|MISBbtrumpet.html|Trumpet\.novib\.(pp|mf|ff)\.
alto-sax-vib|MISaltosaxophone.html|AltoSax\.Vib\.(pp|mf|ff)\.
flute-vib|MISflute.html|Flute\.vib\.(pp|mf|ff)\.
trumpet-vib|MISBbtrumpet.html|Trumpet\.vib\.(pp|mf|ff)\.
soprano-sax|MISsopranosaxophone.html|SopSax\.NoVib\.(pp|mf|ff)\.
soprano-sax-vib|MISsopranosaxophone.html|SopSax\.Vib\.(pp|mf|ff)\.
oboe|MISoboe.html|Oboe\.(pp|mf|ff)\.
bassoon|MISbassoon.html|Bassoon\.(pp|mf|ff)\.
bass-clarinet|MISbassclarinet.html|BassClarinet\.(pp|mf|ff)\.
trombone|MIStenortrombone.html|TenorTrombone\.(pp|mf|ff)\.
horn|MISFrenchhorn.html|Horn\.(pp|mf|ff)\.
tuba|MIStuba.html|Tuba\.(pp|mf|ff)\.
"

wanted=("$@")
while IFS='|' read -r name page pattern; do
  [[ -z "$name" ]] && continue
  if [[ ${#wanted[@]} -gt 0 && ! " ${wanted[*]} " == *" $name "* ]]; then
    continue
  fi
  mkdir -p "$ROOT/$name"
  all_hrefs=$(curl -fsSL "$BASE/$page" | grep -oiE 'href="[^"]*\.aiff?"' | sed -E 's/^href="//I; s/"$//')
  dir_prefix=$(printf '%s\n' "$all_hrefs" | grep '/' | head -n 1 | sed -E 's|/[^/]*$||')
  hrefs=$(printf '%s\n' "$all_hrefs" | grep -E "(^|/)$pattern")
  count=0
  while read -r href; do
    [[ -z "$href" ]] && continue
    if [[ "$href" != */* && -n "$dir_prefix" ]]; then
      href="$dir_prefix/$href"
    fi
    base_name="${href##*/}"
    file="$ROOT/$name/${base_name// /_}"
    count=$((count + 1))
    if [[ -s "$file" ]]; then
      continue
    fi
    echo "  $name: ${file##*/}"
    if ! curl -fsSL --retry 3 -o "$file.part" "$BASE/${href// /%20}"; then
      alt_href=$(printf '%s' "$href" | sed -E 's/\.(pp|mf|ff)\./.\1. /')
      curl -fsSL --retry 3 -o "$file.part" "$BASE/${alt_href// /%20}"
    fi
    mv "$file.part" "$file"
  done <<< "$hrefs"
  echo "$name: $count files in $ROOT/$name"
done <<< "$SETS"
