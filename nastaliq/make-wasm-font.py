from fontTools.ttLib import TTFont
from fontTools.ttLib.tables import DefaultTable
from fontTools.ttLib.tables._f_v_a_r import Axis
from fontTools.varLib.instancer import _TupleVarStoreAdapter
from glyphsLib import load
import sys
import struct

import numpy as np
import kurbopy as kb

base_font = sys.argv[1]
base_sources = sys.argv[2]

base_ttf = TTFont(base_font)
del base_ttf["GPOS"]
# del base_ttf["GDEF"]

source = load(base_sources)

# Category encoding
CATEGORY_MAP = {"Base": 0, "Mark": 1}

# Build binary ANKR table: for each glyph, store glyph ID, category, and anchor data for both masters
# Format:
#   For each glyph: [glyph_id:u16][category:u8][anchor_count:u16]
#   For each anchor: [name_len:u8][name:string][x400:i32][y400:i32][x700:i32][y700:i32]
#
# To minimize parsing time, we'll store glyphs in order by glyph ID for sequential access

glyph_order = base_ttf.getGlyphOrder()
glyph_to_id = {name: idx for idx, name in enumerate(glyph_order)}

# Collect all glyph anchor data
glyph_anchors_data = {}
for glyph in source.glyphs:
    if glyph.name not in glyph_to_id:
        continue

    category_str = glyph.category or "Base"
    category_code = CATEGORY_MAP.get(category_str, 2)  # 2 = Other

    # Get anchors from both layers (400 is layer 0, 700 is layer 1)
    reg_anchors = {
        a.name: (int(a.position.x), int(a.position.y)) for a in glyph.layers[0].anchors
    }
    bold_anchors = {
        a.name: (int(a.position.x), int(a.position.y)) for a in glyph.layers[1].anchors
    }

    # Collect compatible anchors (present in both layers)
    glyph_id = glyph_to_id[glyph.name]
    anchors_list = []
    for anchor_name in reg_anchors:
        if anchor_name in bold_anchors:
            x400, y400 = reg_anchors[anchor_name]
            x700, y700 = bold_anchors[anchor_name]
            anchors_list.append((anchor_name, x400, y400, x700, y700))

    if anchors_list:
        glyph_anchors_data[glyph_id] = (category_code, anchors_list)


# Encode to binary format
def encode_ankr_table(glyph_data):
    buf = bytearray()

    # Sort by glyph ID for efficient parsing
    for glyph_id in sorted(glyph_data.keys()):
        category_code, anchors_list = glyph_data[glyph_id]

        # Write glyph ID, category, and anchor count
        buf.extend(struct.pack("<HBH", glyph_id, category_code, len(anchors_list)))

        # Write each anchor
        for anchor_name, x400, y400, x700, y700 in anchors_list:
            name_bytes = anchor_name.encode("utf-8")
            buf.append(len(name_bytes))
            buf.extend(name_bytes)
            buf.extend(struct.pack("<iiii", x400, y400, x700, y700))

    return bytes(buf)


encoded = encode_ankr_table(glyph_anchors_data)


def add_table(ttf, tag, data):
    class DataTable(DefaultTable.DefaultTable):
        def __init__(self, tag=None):
            DefaultTable.DefaultTable.__init__(self, tag)
            self.data = {}

        def compile(self, ttFont):
            self.data = data
            return self.data

    ttf[tag] = DataTable(tag)


# ---------------------------------------------------------------------------
# PRFL: left/right edge profiles
# ---------------------------------------------------------------------------
# A profile is a 1D polyline: the rightmost (or leftmost) x at each y. These
# are the only boundary points that can be the closest pair when two shapes are
# separated horizontally, so they are a much smaller input to the kerning
# distance loop than the full outline.
#
# The profiles are built once, at the font's default instance only. Interpolating
# profiles between masters proved unreliable because the closest feature can
# move nonlinearly; the shaper uses this table only when the current weight is
# the default, and falls back to the live outlines otherwise.
#
# Binary format (little endian):
#   [magic:4 = "PRD1"][glyph_count:u16]
#   For each glyph, sorted by glyph id:
#     [glyph_id:u16][left_count:u16][right_count:u16][cx:i16][cy:i16]
#     left points:  [x:i16][y:i16] * left_count
#     right points: [x:i16][y:i16] * right_count
#
# Points are unscaled font units, ordered along the profile. (cx, cy) is the
# outline's bounding-box centre, which the shaper needs to apply OUTLINE_SCALE
# in exactly the same way as get_scaled_outline. A side with fewer than two
# points is stored with count 0; the shaper falls back to the outline.

PROFILE_FLATTEN_TOLERANCE = 5.0
PROFILE_SAMPLE_STEP = 2.0
PROFILE_SIMPLIFY_TOLERANCE = 1.5

PRFL_MAGIC = b"PRD1"
PRFL_HEADER = struct.Struct("<4sH")
PRFL_GLYPH_HEADER = struct.Struct("<HHHhh")
PRFL_POINT = struct.Struct("<hh")


def glyph_paths(glyph_set, name):
    """A glyph's contours as kurbopy BezPaths, with composites decomposed."""
    return kb.BezPath.from_drawable(glyph_set[name], glyph_set)


def outline_segments(paths, tolerance):
    """Flatten the contours into closed line segments: (x0, y0, x1, y1)."""
    segments = []
    for path in paths:
        points = [(p.x, p.y) for p in path.flatten(tolerance)]
        if len(points) > 1 and points[-1] == points[0]:
            points.pop()
        if len(points) < 2:
            continue
        for i in range(len(points)):
            x0, y0 = points[i]
            x1, y1 = points[(i + 1) % len(points)]
            segments.append((x0, y0, x1, y1))
    return np.asarray(segments, dtype=np.float64)


def silhouette_points(segments, side, step=PROFILE_SAMPLE_STEP):
    """Sample the rightmost/leftmost x at a dense set of y values."""
    if len(segments) == 0:
        return np.empty((0, 2))
    x0 = segments[:, 0]
    y0 = segments[:, 1]
    x1 = segments[:, 2]
    y1 = segments[:, 3]
    low = np.minimum(y0, y1)
    high = np.maximum(y0, y1)
    # Include every vertex y so horizontal edges and sharp corners are not
    # missed by the regular grid.
    ys = np.unique(
        np.concatenate(
            [
                np.arange(low.min(), high.max() + step, step),
                y0,
                y1,
            ]
        )
    )
    y = ys[:, None]
    span = (low[None, :] - 1e-9 <= y) & (y <= high[None, :] + 1e-9)
    dy = y1 - y0
    with np.errstate(divide="ignore", invalid="ignore"):
        t = (y - y0[None, :]) / dy[None, :]
    x = x0[None, :] + t * (x1 - x0)[None, :]

    # A horizontal segment exists at one y only; both ends are boundary
    # points there, so the facing end is the candidate.
    for i in np.flatnonzero(np.abs(dy) < 1e-12):
        rows = np.abs(ys - y0[i]) < 1e-9
        if rows.any():
            x[rows, i] = max(x0[i], x1[i]) if side == "right" else min(x0[i], x1[i])

    valid = span & np.isfinite(x)
    if side == "right":
        values = np.where(valid, x, -np.inf).max(axis=1)
    else:
        values = np.where(valid, x, np.inf).min(axis=1)
    keep = np.isfinite(values)
    return np.column_stack([ys[keep], values[keep]])


def simplify_profile(points, tolerance=PROFILE_SIMPLIFY_TOLERANCE):
    """Ramer-Douglas-Peucker on (y, x) points, measuring in (x, y)."""
    if len(points) < 3:
        return points
    p = points[:, [1, 0]]
    keep = np.zeros(len(p), dtype=bool)
    keep[0] = keep[-1] = True
    stack = [(0, len(p) - 1)]
    while stack:
        start, end = stack.pop()
        if end <= start + 1:
            continue
        seg = p[end] - p[start]
        length = np.hypot(seg[0], seg[1])
        if length == 0:
            distances = np.hypot(
                p[start + 1 : end, 0] - p[start, 0],
                p[start + 1 : end, 1] - p[start, 1],
            )
        else:
            distances = (
                np.abs(
                    seg[0] * (p[start + 1 : end, 1] - p[start, 1])
                    - seg[1] * (p[start + 1 : end, 0] - p[start, 0])
                )
                / length
            )
        index = int(np.argmax(distances))
        if distances[index] > tolerance:
            keep[start + 1 + index] = True
            stack.append((start, start + 1 + index))
            stack.append((start + 1 + index, end))
    return points[keep]


def profile_polyline(paths, side):
    segments = outline_segments(paths, PROFILE_FLATTEN_TOLERANCE)
    return simplify_profile(silhouette_points(segments, side))


def build_profile_table(font):
    """Build left/right profiles at the font's default instance."""
    axes = {axis.axisTag: axis for axis in font["fvar"].axes}
    if "wght" not in axes:
        raise ValueError("PRFL needs a wght axis")
    default_weight = float(axes["wght"].defaultValue)
    glyph_set = font.getGlyphSet(location={"wght": default_weight})
    order = font.getGlyphOrder()
    profiles = {}
    skipped = 0
    for glyph_id, name in enumerate(order):
        if glyph_id % 200 == 0:
            print(f"  PRFL: glyph {glyph_id}/{len(order)}", flush=True)
        try:
            paths = glyph_paths(glyph_set, name)
        except Exception:
            skipped += 1
            continue
        if not paths:
            skipped += 1
            continue
        try:
            left = profile_polyline(paths, "left")
            right = profile_polyline(paths, "right")
        except Exception:
            skipped += 1
            continue
        if len(left) < 2 and len(right) < 2:
            skipped += 1
            continue
        bounds = None
        for path in paths:
            box = path.bounding_box()
            bounds = box if bounds is None else bounds.union(box)
        if bounds is None:
            skipped += 1
            continue
        centre = bounds.center()
        profiles[glyph_id] = {
            "left": left,
            "right": right,
            "centre": (float(centre.x), float(centre.y)),
        }
    return profiles, skipped


def encode_profile_table(profiles):
    entries = bytearray()
    encoded = 0
    for glyph_id in sorted(profiles):
        profile = profiles[glyph_id]
        left = profile["left"]
        right = profile["right"]
        left_count = len(left)
        right_count = len(right)
        if left_count == 0 and right_count == 0:
            continue
        cx, cy = (int(round(v)) for v in profile["centre"])
        for value in (cx, cy):
            if not -32768 <= value <= 32767:
                raise ValueError(
                    f"glyph {glyph_id}: profile centre {value} does not fit in i16"
                )
        entries += PRFL_GLYPH_HEADER.pack(glyph_id, left_count, right_count, cx, cy)
        for points in (left, right):
            for y, x in points:
                packed = (int(round(x)), int(round(y)))
                for value in packed:
                    if not -32768 <= value <= 32767:
                        raise ValueError(
                            f"glyph {glyph_id}: profile coordinate {value} does not fit in i16"
                        )
                entries += PRFL_POINT.pack(*packed)
        encoded += 1
    return PRFL_HEADER.pack(PRFL_MAGIC, encoded) + bytes(entries)


def decode_profile_table(data):
    magic, count = PRFL_HEADER.unpack_from(data, 0)
    if magic != PRFL_MAGIC:
        raise ValueError(f"bad PRFL magic: {magic!r}")
    offset = PRFL_HEADER.size
    profiles = {}
    for _ in range(count):
        glyph_id, left_count, right_count, cx, cy = PRFL_GLYPH_HEADER.unpack_from(
            data, offset
        )
        offset += PRFL_GLYPH_HEADER.size
        decoded = {"centre": (cx, cy)}
        for side, point_count in (("left", left_count), ("right", right_count)):
            points = np.empty((point_count, 2))
            for i in range(point_count):
                x, y = PRFL_POINT.unpack_from(data, offset)
                offset += PRFL_POINT.size
                points[i] = (y, x)
            decoded[side] = points
        profiles[glyph_id] = decoded
    if offset != len(data):
        raise ValueError(f"PRFL table has {len(data) - offset} trailing bytes")
    return profiles


def validate_profile_table(source, decoded):
    if set(source) != set(decoded):
        raise ValueError("PRFL round-trip changed the glyph set")
    for glyph_id, profile in source.items():
        target = decoded[glyph_id]
        expected_centre = tuple(int(round(v)) for v in profile["centre"])
        if expected_centre != target["centre"]:
            raise ValueError(f"PRFL round-trip mismatch for glyph {glyph_id} (centre)")
        for side in ("left", "right"):
            expected = np.rint(profile[side]).astype(np.int16)
            if not np.array_equal(target[side].astype(np.int16), expected):
                raise ValueError(
                    f"PRFL round-trip mismatch for glyph {glyph_id} ({side})"
                )


def update_varstore(font, tag, orig_axes):
    if tag not in font or not font[tag].table.VarStore:
        return
    store = font[tag].table.VarStore
    tupleVarStore = _TupleVarStoreAdapter.fromItemVarStore(store, orig_axes)
    tupleVarStore.axisOrder = [ax.axisTag for ax in font["fvar"].axes]
    font[tag].table.VarStore = tupleVarStore.asItemVarStore()


def add_axes(font: TTFont, axes):
    fvar = font["fvar"]
    font.ensureDecompiled(True)
    orig_axes = list(fvar.axes)
    nameTable = font["name"]

    for axis_def in axes:
        axis = Axis()
        tag, minvalue, default, maxvalue, name = axis_def.split(":")
        axis.axisTag = tag
        axis.defaultValue = float(default)
        axis.maxValue = float(maxvalue)
        axis.minValue = float(minvalue)
        name = dict(en=name)
        axis.axisNameID = nameTable.addMultilingualName(name, ttFont=font)
        fvar.axes.append(axis)
        for instance in fvar.instances:
            instance.coordinates[axis.axisTag] = axis.defaultValue

    for tag in ["GDEF", "HVAR", "VVAR", "MVAR"]:
        update_varstore(font, tag, orig_axes)


print("Building PRFL profiles...")
prfl_profiles, prfl_skipped = build_profile_table(base_ttf)
prfl_data = encode_profile_table(prfl_profiles)
prfl_decoded = decode_profile_table(prfl_data)
validate_profile_table(prfl_profiles, prfl_decoded)
prfl_points = sum(
    len(profile["left"]) + len(profile["right"]) for profile in prfl_profiles.values()
)
print(
    f"PRFL: {len(prfl_profiles)} glyphs, {prfl_points} points, "
    f"{len(prfl_data)} bytes, {prfl_skipped} skipped"
)

add_table(base_ttf, "ANKR", encoded)
add_table(base_ttf, "PRFL", prfl_data)
add_axes(
    base_ttf,
    [
        "OUTS:100.0:110:140:Outline scale",
        "KERN:30.0:70.0:160.0:Cluster kerning distance",
        "DOTD:10.0:40.0:60.0:Dot avoidance delta",
        "SPAC:200.0:300.0:400.0:Interword space",
    ],
)
base_ttf.save("NotoNastaliqUrdu-VF-with-ankr.ttf")
