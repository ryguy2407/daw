#!/usr/bin/env bash
# Builds "Bedroom Tape": a dry, dampened, warm 70s-ish kit from the AVL
# Drumkits (CC-BY-SA 3.0, Glen MacArthur). Ludwig snare/toms from Red Zeppelin,
# the smaller Pearl 22" kick from Black Pearl, everything run through a
# "4-track tape" chain: slowed ~3% (a touch lower and fatter), muffled decays,
# rolled-off top, gentle tanh saturation.
#
# Usage: tools/kits/bedroom_tape.sh [kits folder]
#   (default ~/.local/share/daw/kits). Downloads the two AVL kits (~32 MB),
#   installs them as "AVL Red Zeppelin" / "AVL Black Pearl", and builds
#   "Bedroom Tape" next to them. Needs curl, python3 and ffmpeg.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
KITS="${1:-$HOME/.local/share/daw/kits}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
BASE=https://www.bandshed.net/sounds/AVLDrumkits_SFZ
curl -fsSLo "$WORK/rz.zip" "$BASE/RED_ZEPPELIN_2023_repack.zip"
curl -fsSLo "$WORK/bp.zip" "$BASE/BLACK_PEARL_2023_repack.zip"
python3 -I -m zipfile -e "$WORK/rz.zip" "$WORK/rz"
python3 -I -m zipfile -e "$WORK/bp.zip" "$WORK/bp"
mkdir -p "$KITS"
RZ="$KITS/AVL Red Zeppelin"; BP="$KITS/AVL Black Pearl"; OUT="$KITS/Bedroom Tape"
rm -rf "$RZ" "$BP"
cp -r "$WORK"/rz/RED_ZEPPELIN_2023_repack "$RZ"
cp -r "$WORK"/bp/BLACK_PEARL_2023_repack "$BP"
mkdir -p "$OUT/samples"
# Common tape chain: slow down 3% (pitch ~ -0.5 semitone), saturate, roll off.
SLOW="asetrate=44100*0.97,aresample=44100:resampler=soxr"
SAT="volume=5dB,asoftclip=type=tanh:oversample=4,volume=-5dB"

# Per piece: source dir | source prefix | out name | extra filters (EQ + decay)
# Decay: afade out from st for d seconds, then atrim to the end of the fade.
pieces=(
  "$BP|36-Pearl-22-Kick|kick|highpass=f=38,equalizer=f=70:t=q:w=1:g=3,equalizer=f=380:t=q:w=1.2:g=-5,lowpass=f=3500,afade=t=out:st=0.12:d=0.30:curve=exp,atrim=0:0.42"
  "$RZ|38-Ludwig-14-Snare|snare|highpass=f=110,equalizer=f=220:t=q:w=1:g=3,equalizer=f=900:t=q:w=1:g=-3,lowpass=f=5500,afade=t=out:st=0.06:d=0.22:curve=exp,atrim=0:0.28"
  "$RZ|40-Ludwig-14-SnareEdge|snare-edge|highpass=f=110,equalizer=f=220:t=q:w=1:g=3,lowpass=f=5500,afade=t=out:st=0.06:d=0.22:curve=exp,atrim=0:0.28"
  "$RZ|37-Ludwig-14-SideStick|sidestick|highpass=f=150,lowpass=f=6000,afade=t=out:st=0.05:d=0.15:curve=exp,atrim=0:0.2"
  "$RZ|41-Ludwig-16-FloorTom|floor-tom|highpass=f=50,equalizer=f=500:t=q:w=1:g=-4,lowpass=f=4000,afade=t=out:st=0.15:d=0.45:curve=exp,atrim=0:0.6"
  "$RZ|45-Ludwig-14-Tom|tom|highpass=f=70,equalizer=f=600:t=q:w=1:g=-4,lowpass=f=4500,afade=t=out:st=0.12:d=0.40:curve=exp,atrim=0:0.52"
  "$RZ|42-Sabian-13-HatClosed|hat-closed|highpass=f=300,lowpass=f=7000,volume=-3dB"
  "$RZ|44-Sabian-13-HatPedal|hat-pedal|highpass=f=300,lowpass=f=7000,volume=-3dB"
  "$RZ|46-Sabian-13-HatSemi|hat-open|highpass=f=300,lowpass=f=7000,volume=-3dB"
  "$RZ|49-Zildjian-20-Crash|crash|highpass=f=200,lowpass=f=6500,volume=-5dB"
  "$RZ|51-Zildjian-24-Ride|ride|highpass=f=200,lowpass=f=6500,volume=-4dB"
  "$RZ|53-Zildjian-24-RideBell|ride-bell|highpass=f=200,lowpass=f=6500,volume=-4dB"
  "$RZ|54-Tambourine|tambourine|highpass=f=300,lowpass=f=7500,volume=-4dB"
  "$RZ|56-Cowbell|cowbell|highpass=f=200,lowpass=f=6000,volume=-4dB"
  "$RZ|61-Maraca|shaker|highpass=f=300,lowpass=f=7500,volume=-3dB"
)

for p in "${pieces[@]}"; do
  IFS='|' read -r dir prefix name fx <<<"$p"
  for v in 1 2 3 4 5; do
    ffmpeg -v error -y -i "$dir/$prefix-$v.wav" \
      -af "$SLOW,$fx,$SAT,afade=t=in:d=0.0005" \
      -ac 1 -ar 44100 -c:a pcm_s24le "$OUT/samples/$name-$v.wav"
  done
done
echo "samples done"
python3 -I "$HERE/bedroom_tape_sfz.py" "$OUT/Bedroom Tape.sfz"
cp "$HERE/BEDROOM_TAPE_LICENSE.txt" "$OUT/LICENSE.txt"
echo "Installed AVL Red Zeppelin, AVL Black Pearl and Bedroom Tape in $KITS"
