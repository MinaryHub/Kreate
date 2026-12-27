"""Builds `src/human.bin`, the base figure Kreate's people are made from.

    python -I tools/build_data.py DATA src/human.bin

DATA is a folder holding `mpfb2/` and `faceunits01/`: the MakeHuman base mesh
and its shapes as MPFB 2 publishes them, and the Face Units pack by Mika
Suominen. Both are CC0 1.0. (The folder `src/anny/data` of
github.com/naver/anny carries the two as they were published.)

What is done to them here, once, so that the program does not have to:

- The body, tongue, teeth and lashes are kept; clothing helpers and anatomy
  that a dressed figure does not show are left out, and the body is smoothed
  over there: it is a mannequin.
- The 348 whole-body shapes (ancestry, sex, age, build, height, proportions)
  are one linear space, stored as its principal shapes: a tenth of the size,
  and nowhere more than a fraction of a millimetre off.
- The detail shapes are gathered into sliders, a left and a right in one.
- The skeleton's 53 bones are given Kreate's names for a figure's bones.
- The masks the skin is painted by (lips, brows, scalp, ...) are drawn.

The file is a header of JSON, then arrays, all of it deflated. `src/blob.rs`
reads it.
"""

import gzip
import json
import os
import sys
import zlib

import numpy as np

DATA, OUT = sys.argv[1], sys.argv[2]
MH = os.path.join(DATA, "mpfb2")
T = os.path.join(MH, "targets")
FACS = os.path.join(DATA, "faceunits01", "targets", "faceunits")
ALL = 19158
BODY = 13380

# --- reading -----------------------------------------------------------------


def load_target(path):
    out = np.zeros((ALL, 3))
    opener = gzip.open if path.endswith(".gz") else open
    with opener(path, "rt") as f:
        for line in f:
            s = line.split()
            if len(s) == 4 and s[0].isdigit():
                out[int(s[0])] = [float(x) for x in s[1:]]
    return out


def target(name):
    return load_target(os.path.join(T, name + ".target.gz"))


positions, uvs, faces, face_uvs, face_groups = [], [], [], [], []
group = ""
with open(os.path.join(MH, "3dobjs", "base.obj")) as f:
    for line in f:
        s = line.split()
        if not s:
            continue
        if s[0] == "v":
            positions.append([float(x) for x in s[1:4]])
        elif s[0] == "vt":
            uvs.append([float(x) for x in s[1:3]])
        elif s[0] == "g":
            group = s[1]
        elif s[0] == "f":
            c = [tuple(int(x) - 1 for x in p.split("/")[:2]) for p in s[1:]]
            faces.append([v for v, _ in c])
            face_uvs.append([t for _, t in c])
            face_groups.append(group)
base = np.array(positions)
uvs = np.array(uvs)
mirror = np.zeros(ALL, int)
with open(os.path.join(MH, "mesh_metadata", "hm08.mirror")) as f:
    for line in f:
        s = line.split()
        mirror[int(s[0])] = int(s[1])
with open(os.path.join(MH, "mesh_metadata", "basemesh_vertex_groups.json")) as f:
    groups = {k: [i for a, b in v for i in range(a, b + 1)] for k, v in json.load(f).items()}

# --- what is kept ------------------------------------------------------------

KEPT_GROUPS = ["body", "helper-tongue", "helper-upper-teeth", "helper-lower-teeth"] + [
    f"helper-{s}-eyelashes-{n}" for s in "lr" for n in (1, 2)
]
kept_faces = [i for i, g in enumerate(face_groups) if g in KEPT_GROUPS]
kept = np.array(sorted({v for i in kept_faces for v in faces[i]}))
print("kept", len(kept), "points,", len(kept_faces), "faces")

BONES = {
    "pelvis": "Hips",
    "spine_01": "Spine",
    "spine_02": "Spine",
    "spine_03": "Chest",
    "neck_01": "Neck",
    "head": "Head",
}
SIDE = {
    "clavicle": "Shoulder",
    "upperarm": "UpperArm",
    "lowerarm": "ForeArm",
    "hand": "Hand",
    "thigh": "Thigh",
    "calf": "Shin",
    "foot": "Foot",
    "ball": "Toe",
}
for s, S in (("l", "L"), ("r", "R")):
    for k, v in SIDE.items():
        BONES[f"{k}_{s}"] = f"{v}.{S}"
    for finger in ("thumb", "index", "middle", "ring", "pinky"):
        for n in (1, 2, 3):
            BONES[f"{finger}_0{n}_{s}"] = f"{finger.capitalize()}{n}.{S}"

with open(os.path.join(MH, "rigs", "standard", "rig.game_engine.json")) as f:
    rig = json.load(f)
rig = {k: v for k, v in rig.get("bones", rig).items() if k in BONES}
with open(os.path.join(MH, "rigs", "standard", "weights.game_engine.json")) as f:
    rig_weights = json.load(f)["weights"]

# Points that are no part of the mesh but move with it: where the joints are,
# and the eyeballs' middles and fronts. Each the mean of some of the base's.
points, point_index = [], {}


def point(verts):
    key = tuple(sorted(verts))
    if key not in point_index:
        point_index[key] = len(points)
        points.append(list(key))
    return point_index[key]


def joint(end):
    if end["strategy"] == "CUBE":
        return point(groups[end["cube_name"]])
    raise SystemExit(f"a joint placed by {end['strategy']}")


bones = []
for old, new in BONES.items():
    if any(b["name"] == new for b in bones):
        # The second half of a bone that was two.
        next(b for b in bones if b["name"] == new)["tail"] = joint(rig[old]["tail"])
        continue
    parent = BONES.get(rig[old]["parent"])
    bones.append(
        {
            "name": new,
            "parent": parent,
            "head": joint(rig[old]["head"]),
            "tail": joint(rig[old]["tail"]),
        }
    )
bones.sort(key=lambda b: 0)  # as listed: parents first
seen = set()
for b in bones:
    assert b["parent"] is None or b["parent"] in seen, b
    seen.add(b["name"])

eyes = []
for s, first in (("l", 14598), ("r", 14670)):
    ring = list(range(first, first + 72))
    z = base[ring, 2]
    front = [v for v, d in zip(ring, z) if d > z.max() - 1e-3]
    back = [v for v, d in zip(ring, z) if d < z.min() + 1e-3]
    assert len(front) == len(back) == 8
    eyes.append({"front": point(front), "back": point(back)})

# --- a mannequin -------------------------------------------------------------

neighbours = [set() for _ in range(ALL)]
for f in faces:
    for a, b in zip(f, f[1:] + f[:1]):
        neighbours[a].add(b)
        neighbours[b].add(a)


def grow(region, times):
    region = set(region)
    for _ in range(times):
        region |= {n for v in region for n in neighbours[v]}
    return {v for v in region if v < BODY}


moved = np.zeros(ALL, bool)
for name in ("nipple-size-incr", "nipple-point-incr"):
    moved |= np.linalg.norm(target("breast/" + name), axis=1) > 0.004
chest = set()
for side in (moved & (base[:, 0] > 0), moved & (base[:, 0] < 0)):
    middle = base[side].mean(0)
    chest |= {v for v in range(BODY) if np.linalg.norm(base[v] - middle) < 0.65}


from PIL import Image  # noqa: E402  (only the masks need it)


def mask_picture(name, size=None):
    im = Image.open(os.path.join(MH, "textures", f"mpfb_{name}.jpg")).convert("L")
    if size:
        im = im.resize((size, size), Image.LANCZOS)
    return np.asarray(im, float) / 255


uv_of_vertex = {}
for f, t in zip(faces, face_uvs):
    for v, u in zip(f, t):
        uv_of_vertex.setdefault(v, u)
crotch_mask = mask_picture("crotch")
n = crotch_mask.shape[0]
crotch = {
    v
    for v in range(BODY)
    if crotch_mask[
        min(n - 1, int((1 - uvs[uv_of_vertex[v]][1]) * n)), min(n - 1, int(uvs[uv_of_vertex[v]][0] * n))
    ]
    > 0.5
}
crotch = grow(crotch, 1)
# Cloth is stretched across the seat rather than following it in.
level = {k: base[groups[k], 1].mean() for k in ("joint-pelvis", "joint-spine-4", "joint-l-upper-leg")}
seat = {
    v
    for v in range(BODY)
    if abs(base[v, 0]) < 0.42
    and base[v, 2] < base[groups["joint-pelvis"], 2].mean()
    and level["joint-l-upper-leg"] - 1.2 < base[v, 1] < level["joint-spine-4"] + 0.1
}
print("smoothed over:", len(chest), len(crotch), len(seat), "points")

smooth = np.array(sorted(chest | crotch | seat))
at = {v: i for i, v in enumerate(smooth)}
ring2 = grow(smooth, 2)
all_near = np.array(sorted(ring2))
near = {v: i for i, v in enumerate(all_near)}
# The surface of least bending through what surrounds each region: the
# Laplacian of the Laplacian is nothing inside it.
inner = np.array(sorted(grow(smooth, 1)))
L = np.zeros((len(inner), len(all_near)))
for r, v in enumerate(inner):
    ns = [w for w in neighbours[v] if w < BODY]
    L[r, near[v]] = -1
    for w in ns:
        L[r, near[w]] += 1 / len(ns)
# Drawn a little taut over the chest, or it would keep the slope it comes in
# with and rise to a point.
taut = []
for v in chest:
    for w in neighbours[v]:
        row = np.zeros(len(all_near))
        row[near[v]], row[near[w]] = 0.1, -0.1
        taut.append(row)
L = np.concatenate([L, np.array(taut)])
free = np.array([near[v] for v in smooth])
fixed = np.array([i for i in range(len(all_near)) if i not in set(free)])
SOLVE = -np.linalg.pinv(L[:, free]) @ L[:, fixed]


def mannequin(a):
    """The shape or the move `a`, smoothed over."""
    a = a.copy()
    a[smooth] = SOLVE @ a[all_near[fixed]]
    return a


def reduce(a):
    """The kept points, then the points that are means of others."""
    return np.concatenate([a[kept], np.array([a[p].mean(0) for p in points])])


# Metres, standing up Z and facing -Y, as Kreate's figures do. MakeHuman's are
# decimetres, up Y and facing +Z.
def turned(a):
    return np.stack([a[..., 0], -a[..., 2], a[..., 1]], axis=-1) * 0.1


def shape(a):
    return turned(reduce(mannequin(a)))


base_shape = shape(base)
kept_at = {v: i for i, v in enumerate(kept)}
mirror_kept = [kept_at[mirror[v]] for v in kept]
for p in points:
    mirror_kept.append(len(kept) + point_index[tuple(sorted(mirror[v] for v in p))])
mirror_kept = np.array(mirror_kept)
FLIP = np.array([-1.0, 1.0, 1.0])
base_shape = (base_shape + base_shape[mirror_kept] * FLIP) / 2
half = np.array([i for i in range(len(mirror_kept)) if i <= mirror_kept[i]])

# --- the arrays --------------------------------------------------------------

arrays, chunks = [], []


def put(name, a):
    a = np.ascontiguousarray(a)
    kind = {"int8": "i8", "uint8": "u8", "int16": "i16", "uint16": "u16", "float32": "f32"}[a.dtype.name]
    raw = a.astype(a.dtype.newbyteorder("<")).tobytes()
    if a.itemsize > 1:
        # Like bytes together, which deflate makes less of.
        raw = np.frombuffer(raw, np.uint8).reshape(-1, a.itemsize).T.tobytes()
    arrays.append({"name": name, "kind": kind, "count": int(a.size)})
    chunks.append(raw)


def fit(a):
    assert np.abs(a).max() < 32768, np.abs(a).max()
    return a.astype(np.int16)


# --- the whole body ----------------------------------------------------------

AGES = ["baby", "child", "young", "old"]
SEXES = ["female", "male"]
LEVELS = ["min", "average", "max"]
RACES = ["african", "asian", "caucasian"]
macro, keys = [], []


def add_macro(key, name):
    path = os.path.join(T, "macrodetails", name + ".target.gz")
    if os.path.exists(path):
        macro.append(shape(load_target(path)))
        keys.append(key)
    else:
        assert "baby" in name and "proportions" in name, name


for r, race in enumerate(RACES):
    for s, sex in enumerate(SEXES):
        for a, age in enumerate(AGES):
            add_macro([0, r, s, a], f"{race}-{sex}-{age}")
for s, sex in enumerate(SEXES):
    for a, age in enumerate(AGES):
        for m, muscle in enumerate(LEVELS):
            for w, weight in enumerate(LEVELS):
                stem = f"universal-{sex}-{age}-{muscle}muscle-{weight}weight"
                add_macro([1, s, a, m, w], stem)
                stem = f"{sex}-{age}-{muscle}muscle-{weight}weight"
                for e, end in enumerate(("minheight", "maxheight")):
                    add_macro([2 + e, s, a, m, w], f"height/{stem}-{end}")
                for e, end in enumerate(("uncommonproportions", "idealproportions")):
                    add_macro([4 + e, s, a, m, w], f"proportions/{stem}-{end}")
macro = np.array(macro)
macro = (macro + macro[:, mirror_kept] * FLIP) / 2
flat = macro[:, half].reshape(len(macro), -1)
U, sv, Vt = np.linalg.svd(flat, full_matrices=False)
COMPONENTS = 130
STEP = 4e-5
most = np.abs(U[:, :COMPONENTS]).max(0)
mix = U[:, :COMPONENTS] / most
shapes = np.rint(Vt[:COMPONENTS] * (sv[:COMPONENTS] * most)[:, None] / STEP)
back = (mix @ shapes * STEP).reshape(len(macro), -1, 3)
off = np.linalg.norm(back - flat.reshape(back.shape), axis=2) * 1000
print("whole-body shapes: %d, off by %.3f mm (rms), %.2f (99.9%%), %.1f (most)" % (
    len(macro), np.sqrt((off**2).mean()), np.quantile(off, 0.999), off.max()))

base_q = np.rint(base_shape / 1e-5).astype(np.int64)
put("base_hi", fit(base_q >> 8))
put("base_lo", (base_q & 255).astype(np.uint8))
put("mirror", mirror_kept.astype(np.uint16))
put("half", half.astype(np.uint16))
put("mix", mix.astype(np.float32))
put("shapes", fit(shapes.reshape(COMPONENTS, -1, 3).transpose(0, 2, 1)))

# --- the sliders -------------------------------------------------------------


def both(*stems):
    return [f"{s}-{t}" for t in stems for s in "lr"]


def pair(group, stems, down="decr", up="incr"):
    return (
        [f"{group}/{s}-{down}" for s in stems],
        [f"{group}/{s}-{up}" for s in stems],
    )


SLIDERS = {
    # The head and the face as a whole.
    "head_width": pair("head", ["head-scale-horiz"]),
    "head_height": pair("head", ["head-scale-vert"]),
    "head_depth": pair("head", ["head-scale-depth"]),
    "head_back": pair("head", ["head-back-scale-depth"]),
    "face_fullness": pair("head", ["head-fat"]),
    "face_age": pair("head", ["head-age"]),
    "face_oval": ([], ["head/head-oval"]),
    "face_round": ([], ["head/head-round"]),
    "face_square": ([], ["head/head-square"]),
    "face_long": ([], ["head/head-rectangular"]),
    "face_heart": ([], ["head/head-invertedtriangular"]),
    "face_pear": ([], ["head/head-triangular"]),
    "face_diamond": ([], ["head/head-diamond"]),
    "forehead_height": pair("forehead", ["forehead-scale-vert"]),
    "forehead_depth": pair("forehead", ["forehead-trans"], "backward", "forward"),
    "forehead_round": pair("forehead", ["forehead-nubian"]),
    "temples": pair("forehead", ["forehead-temple"]),
    "asymmetry": (
        [],
        [
            "asym/asym-brown-1-l",
            "asym/asym-eye-3-r",
            "asym/asym-nose-1-l",
            "asym/asym-mouth-1-r",
            "asym/asym-jaw-1-l",
            "asym/asym-cheek-1-r",
        ],
    ),
    # Eyes and brows.
    "brow_height": pair("eyebrows", ["eyebrows-trans"], "down", "up"),
    "brow_angle": pair("eyebrows", ["eyebrows-angle"], "down", "up"),
    "brow_depth": pair("eyebrows", ["eyebrows-trans"], "backward", "forward"),
    "eye_size": pair("eyes", both("eye-scale")),
    "eye_spacing": pair("eyes", both("eye-trans"), "in", "out"),
    "eye_height": pair("eyes", both("eye-trans"), "down", "up"),
    "eye_open": pair("eyes", both("eye-height1", "eye-height2", "eye-height3")),
    "eye_depth": pair("eyes", both("eye-push1", "eye-push2"), "in", "out"),
    "eye_inner_corner": pair("eyes", both("eye-corner1"), "down", "up"),
    "eye_outer_corner": pair("eyes", both("eye-corner2"), "down", "up"),
    "eyelid_fold": pair("eyes", both("eye-eyefold"), "down", "up"),
    "eyelid_fold_angle": pair("eyes", both("eye-eyefold-angle"), "down", "up"),
    "eyelid_fold_round": pair("eyes", both("eye-eyefold"), "concave", "convex"),
    "epicanthic_fold": pair("eyes", both("eye-epicanthus"), "out", "in"),
    "eye_bags": pair("eyes", both("eye-bag")),
    # Nose.
    "nose_length": pair("nose", ["nose-scale-vert"]),
    "nose_width": pair("nose", ["nose-scale-horiz"]),
    "nose_depth": pair("nose", ["nose-scale-depth"]),
    "nose_height": pair("nose", ["nose-trans"], "down", "up"),
    "nose_bridge": pair("nose", ["nose-greek"]),
    "nose_hump": pair("nose", ["nose-hump"]),
    "nose_curve": pair("nose", ["nose-curve"], "concave", "convex"),
    "nose_bridge_width": pair("nose", ["nose-width1"]),
    "nose_middle_width": pair("nose", ["nose-width2"]),
    "nose_base_width": pair("nose", ["nose-width3"]),
    "nose_tip_height": pair("nose", ["nose-point"], "down", "up"),
    "nose_tip_width": pair("nose", ["nose-point-width"]),
    "nose_base_height": pair("nose", ["nose-base"], "down", "up"),
    "nose_volume": pair("nose", ["nose-volume"]),
    "nostril_width": pair("nose", ["nose-nostrils-width"]),
    "nostril_angle": pair("nose", ["nose-nostrils-angle"], "down", "up"),
    "nostril_flare": pair("nose", ["nose-flaring"]),
    # Mouth.
    "mouth_width": pair("mouth", ["mouth-scale-horiz"]),
    "mouth_height": pair("mouth", ["mouth-trans"], "down", "up"),
    "mouth_depth": pair("mouth", ["mouth-trans"], "backward", "forward"),
    "mouth_corners": pair("mouth", ["mouth-angles"], "down", "up"),
    "lip_height": pair("mouth", ["mouth-scale-vert"]),
    "upper_lip_volume": pair("mouth", ["mouth-upperlip-volume"]),
    "upper_lip_height": pair("mouth", ["mouth-upperlip-height"]),
    "upper_lip_width": pair("mouth", ["mouth-upperlip-width"]),
    "lower_lip_volume": pair("mouth", ["mouth-lowerlip-volume"]),
    "lower_lip_height": pair("mouth", ["mouth-lowerlip-height"]),
    "lower_lip_width": pair("mouth", ["mouth-lowerlip-width"]),
    "cupids_bow": pair("mouth", ["mouth-cupidsbow"]),
    "philtrum": pair("mouth", ["mouth-philtrum-volume"]),
    "laugh_lines": pair("mouth", ["mouth-laugh-lines"], "out", "in"),
    "dimples": pair("mouth", ["mouth-dimples"], "out", "in"),
    # Jaw, chin and cheeks.
    "chin_height": pair("chin", ["chin-height"]),
    "chin_width": pair("chin", ["chin-width"]),
    "chin_depth": pair("chin", ["chin-prominent"]),
    "chin_cleft": pair("chin", ["chin-cleft"]),
    "chin_point": ([], ["chin/chin-triangle"]),
    "jaw_width": pair("chin", ["chin-bones"]),
    "jaw_depth": pair("chin", ["chin-prognathism"]),
    "jaw_drop": pair("chin", ["chin-jaw-drop"]),
    "cheekbones": pair("cheek", both("cheek-bones")),
    "cheek_volume": pair("cheek", both("cheek-volume")),
    "cheek_inner": pair("cheek", both("cheek-inner")),
    "cheek_height": pair("cheek", both("cheek-trans"), "down", "up"),
    # Ears.
    "ear_size": pair("ears", both("ear-scale")),
    "ear_height": pair("ears", both("ear-scale-vert")),
    "ear_depth": pair("ears", both("ear-scale-depth")),
    "ear_lobe": pair("ears", both("ear-lobe")),
    "ear_out": pair("ears", both("ear-wing")),
    "ear_tilt": pair("ears", both("ear-rot"), "forward", "backward"),
    "ear_point": pair("ears", both("ear-shape"), "round", "pointed"),
    # Neck and torso.
    "neck_length": pair("neck", ["measure-neck-height"]),
    "neck_width": pair("neck", ["measure-neck-circ"]),
    "neck_forward": pair("neck", ["neck-trans"], "backward", "forward"),
    "double_chin": pair("neck", ["neck-double"]),
    "shoulder_width": pair("torso", ["measure-shoulder-dist"]),
    "torso_length": pair("torso", ["torso-scale-vert"]),
    "torso_width": pair("torso", ["torso-scale-horiz"]),
    "torso_depth": pair("torso", ["torso-scale-depth"]),
    "v_shape": pair("torso", ["torso-vshape"]),
    "back_muscle": pair("torso", ["torso-muscle-dorsi"]),
    "waist": pair("torso", ["measure-waist-circ"]),
    "belly": pair("stomach", ["stomach-tone"]),
    "hips": pair("hip", ["hip-scale-horiz"]),
    # Arms and hands.
    "upper_arm_length": pair("arms", both("upperarm-scale-vert")),
    "forearm_length": pair("arms", both("lowerarm-scale-vert")),
    "arm_fat": pair("arms", both("upperarm-fat", "lowerarm-fat")),
    "arm_muscle": pair("arms", both("upperarm-muscle", "lowerarm-muscle")),
    "shoulder_muscle": pair("arms", both("upperarm-shoulder-muscle")),
    "hand_size": pair("hands", both("hand-scale")),
    "finger_length": pair("hands", both("hand-fingers-length")),
    "finger_width": pair("hands", both("hand-fingers-diameter")),
    "finger_spread": pair("hands", both("hand-fingers-distance")),
    # Legs and feet.
    "thigh_length": pair("legs", ["upperlegs-height"]),
    "shin_length": pair("legs", ["lowerlegs-height"]),
    "leg_fat": pair("legs", both("upperleg-fat", "lowerleg-fat")),
    "leg_muscle": pair("legs", both("upperleg-muscle", "lowerleg-muscle")),
    "knees": pair("legs", both("leg-valgus")),
    "foot_size": pair("feet", both("foot-scale")),
    "foot_width": pair("feet", both("foot-scale-horiz")),
}
EXPRESSIONS = sorted(f[: -len(".target")] for f in os.listdir(FACS) if f.endswith(".target"))

DETAIL_STEP = 2e-5
runs, moves, sparse = [], [], []


def put_sparse(a):
    """A move of a few points: where, as runs skipped and kept, and by how much."""
    q = np.rint(a / DETAIL_STEP).astype(int)
    on = np.concatenate([[False], np.abs(q).max(1) > 0, [False]])
    edges = np.nonzero(on[1:] != on[:-1])[0]
    before = 0
    for start, end in edges.reshape(-1, 2):
        runs.extend([start - before, end - start])
        before = end
        moves.append(q[start:end])
    sparse.append(len(edges) // 2)


sliders = []
for name, (down, up) in SLIDERS.items():
    for side in (down, up):
        total = np.zeros((ALL, 3))
        for stem in side:
            total += target(stem)
        put_sparse(shape(total))
    sliders.append({"name": name, "signed": bool(down)})
for name in EXPRESSIONS:
    put_sparse(shape(load_target(os.path.join(FACS, name + ".target"))))
put("sparse", np.array(sparse, np.uint16))
put("runs", np.array(runs, np.uint16))
put("moves", fit(np.concatenate(moves).T))

# --- the faces ---------------------------------------------------------------

quads = np.array([[kept_at[v] for v in faces[i]] for i in kept_faces])
corner_uv = np.array([face_uvs[i] for i in kept_faces])
used = np.unique(corner_uv)
uv_at = {t: i for i, t in enumerate(used)}
put("quads", quads.astype(np.uint16))
put("corner_uv", np.vectorize(uv_at.get)(corner_uv).astype(np.uint16))
put("uv", np.rint(uvs[used] * 65535).astype(np.uint16))

# The suit: the body's own sheet of the texture, down from the collar. The
# sheet ends at the wrists and the ankles.
body_faces = [n for n, i in enumerate(kept_faces) if face_groups[i] == "body"]
parent = list(range(len(uvs)))


def root(x):
    while parent[x] != x:
        parent[x] = parent[parent[x]]
        x = parent[x]
    return x


for n in body_faces:
    c = corner_uv[n]
    for t in c[1:]:
        parent[root(t)] = root(c[0])
islands = {}
for n in body_faces:
    islands.setdefault(root(corner_uv[n][0]), []).append(n)
sheet = max(islands.values(), key=len)
COLLAR = 0
print("texture sheets:", sorted(len(f) for f in islands.values()))
# The collar is a loop of edges round the foot of the neck: from an edge
# across the throat, on over each point to the edge opposite.
faces_of = {}
for n in body_faces:
    q = [int(v) for v in quads[n]]
    for a, b in zip(q, q[1:] + q[:1]):
        faces_of.setdefault(frozenset((a, b)), []).append(n)
edges_at = {}
for e in faces_of:
    for v in e:
        edges_at.setdefault(v, []).append(e)


def loop_from(edge):
    edge = frozenset(edge)
    start, loop = edge, [edge]
    v = max(edge)
    while len(loop) < 400:
        if len(edges_at[v]) != 4:
            return None
        beside = {f for f in faces_of[edge]}
        on = [e for e in edges_at[v] if e != edge and not beside & set(faces_of[e])]
        if len(on) != 1:
            return None
        edge = on[0]
        if edge == start:
            return loop
        loop.append(edge)
        v = next(w for w in edge if w != v)
    return None


throat = base_shape[: len(kept)]
collars = []
for e in faces_of:
    a, b = tuple(e)
    if min(abs(throat[a, 0]), abs(throat[b, 0])) < 1e-6 and max(throat[a, 1], throat[b, 1]) < 0:
        loop = loop_from(e)
        if loop:
            z = np.array([throat[v, 2] for l in loop for v in l])
            y = np.array([throat[v, 1] for l in loop for v in l])
            if z.min() > throat[:, 2].max() - 0.42 and y.max() > 0.0:
                collars.append((z.mean(), z.min(), z.max(), len(loop), loop))
collars.sort(key=lambda c: c[0])
top_z = throat[:, 2].max()
for c in collars:
    print("a loop round the neck: %.3f (%.3f to %.3f) below the crown, %d edges" % (top_z - c[0], top_z - c[2], top_z - c[1], c[3]))
collar = set(collars[COLLAR][4])
below = set()
todo = [min(sheet, key=lambda n: throat[quads[n], 2].mean())]
while todo:
    n = todo.pop()
    if n in below:
        continue
    below.add(n)
    q = [int(v) for v in quads[n]]
    for a, b in zip(q, q[1:] + q[:1]):
        e = frozenset((a, b))
        if e not in collar:
            todo.extend(m for m in faces_of[e] if m not in below)
part = np.zeros(len(quads), np.uint8)
PARTS = ["skin", "suit", "mouth", "teeth", "lashes"]
for n in sheet:
    if n in below:
        part[n] = 1
for n, i in enumerate(kept_faces):
    if "tongue" in face_groups[i]:
        part[n] = 2
    if "teeth" in face_groups[i]:
        part[n] = 3
    if "lashes" in face_groups[i]:
        part[n] = 4
# A figure is never made undressed.
assert (part == 1).sum() > 0.9 * len(sheet), (part == 1).sum()
assert all(part[n] == 1 for n in sheet if throat[quads[n], 2].max() < top_z - 0.36)
put("part", part)

# --- the weights -------------------------------------------------------------

names = [b["name"] for b in bones]
weights = np.zeros((len(kept), len(bones)))
for old, pairs in rig_weights.items():
    if old in BONES:
        for v, w in pairs:
            if v in kept_at:
                weights[kept_at[v], names.index(BONES[old])] += w
order = np.argsort(-weights, axis=1)[:, :4]
top = np.take_along_axis(weights, order, 1)
bare = top.sum(1) < 1e-6
print("points with no weight:", bare.sum())
order[bare, 0], top[bare, 0] = names.index("Head"), 1
top /= top.sum(1, keepdims=True)
mirror_mesh = mirror_kept[: len(kept)]
put("bone", order.astype(np.uint8).T)
put("weight", np.rint(top * 255).astype(np.uint8).T)

# --- the masks the skin is painted by ----------------------------------------

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "masks.py")).read())

header = json.dumps(
    {
        "points": int(len(kept)),
        "extra": int(len(points)),
        "faces": int(len(quads)),
        "components": COMPONENTS,
        "step": STEP,
        "detail_step": DETAIL_STEP,
        "keys": keys,
        "sliders": sliders,
        "expressions": EXPRESSIONS,
        "bones": bones,
        "eyes": eyes,
        "parts": PARTS,
        "masks": {"size": MASK, "names": MASKS},
        "arrays": arrays,
    },
    separators=(",", ":"),
).encode()
body = len(header).to_bytes(4, "little") + header + b"".join(chunks)
packed = zlib.compress(body, 9)
with open(OUT, "wb") as f:
    f.write(b"KHUMAN1\n" + len(body).to_bytes(4, "little") + packed)
for a, c in zip(arrays, chunks):
    print("%-12s %8.1f KB -> %7.1f KB" % (a["name"], len(c) / 1e3, len(zlib.compress(c, 9)) / 1e3))
print("in all %.2f MB -> %.2f MB" % (len(body) / 1e6, len(packed) / 1e6))
