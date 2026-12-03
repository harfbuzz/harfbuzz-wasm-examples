from fontTools.ttLib import TTFont
from fontTools.ttLib.tables import DefaultTable
from fontTools.ttLib.tables._f_v_a_r import Axis
from fontTools.varLib.instancer import _TupleVarStoreAdapter
from glyphsLib import load
import sys
import struct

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
        buf.extend(struct.pack('<HBH', glyph_id, category_code, len(anchors_list)))
        
        # Write each anchor
        for anchor_name, x400, y400, x700, y700 in anchors_list:
            name_bytes = anchor_name.encode('utf-8')
            buf.append(len(name_bytes))
            buf.extend(name_bytes)
            buf.extend(struct.pack('<iiii', x400, y400, x700, y700))
    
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


add_table(base_ttf, "ANKR", encoded)
add_axes(
    base_ttf,
    [
        "OUTS:1.0:1.2:1.6:Outline Scale",
        "KERN:40.0:70.0:300.0:Cluster kerning distance",
        "DOTD:40.0:70.0:100.0:Dot avoidance jump delta",
    ],
)
base_ttf.save("NotoNastaliqUrdu-VF-with-ankr.ttf")
