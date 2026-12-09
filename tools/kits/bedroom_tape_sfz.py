"""Writes the Bedroom Tape .sfz (General MIDI drum map)."""
import sys

out = sys.argv[1]
layers = [(1, 26), (27, 52), (53, 77), (78, 102), (103, 127)]
# (keys, sample name, extra group opcodes)
pieces = [
    ([35, 36], "kick", ""),
    ([37], "sidestick", ""),
    ([38], "snare", ""),
    ([40], "snare-edge", ""),
    ([41, 43], "floor-tom", ""),
    ([45, 47], "tom", ""),
    ([48, 50], "tom", "tune=300"),
    ([42], "hat-closed", "group=1 off_by=1 off_mode=fast"),
    ([44], "hat-pedal", "group=1 off_by=1 off_mode=fast"),
    ([46], "hat-open", "group=1 off_by=1 off_mode=normal"),
    ([49, 52, 55, 57], "crash", ""),
    ([51, 59], "ride", ""),
    ([53], "ride-bell", ""),
    ([54], "tambourine", ""),
    ([56], "cowbell", ""),
    ([69, 70], "shaker", ""),
]
lines = [
    "// Bedroom Tape: a dry, dampened, warm 70s-style kit for lo-fi bedroom pop.",
    "// Made from AVL Drumkits (Red Zeppelin + Black Pearl) by Glen MacArthur,",
    "// CC-BY-SA 3.0 (see LICENSE.txt). Samples slowed 3%, muffled, saturated.",
    "",
    "<control> default_path=samples/",
    "<global> volume=7",
    "",
]
for keys, name, extra in pieces:
    for k in keys:
        lines.append(f"// {name}")
        lines.append(f"<group> key={k} {extra}".rstrip())
        for i, (lo, hi) in enumerate(layers, 1):
            lines.append(f"<region> lovel={lo} hivel={hi} sample={name}-{i}.wav")
        lines.append("")
open(out, "w").write("\n".join(lines))
