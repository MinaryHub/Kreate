"""Builds `src/scan.bin`, the figure measured from people.

    python -I tools/build_scan.py MAKEHUMAN GNM src/scan.bin

MAKEHUMAN is the folder `build_data.py` reads. GNM is a folder holding four
files of github.com/google/GNM, all of them Apache-2.0 (the tongue's movements
in them are MIT, by Salvador Medina; see THIRD_PARTY.md):

- `gnm_body.npz`: the whole body, its shapes, joints and weights;
- `gnm_head.npz`: the head alone, with the same face shapes;
- `gnm_openxr_head.npz`: the expressions;
- `identity_decoder_model.npz`: which of those shapes the heads of either sex
  and of each ancestry have.

Google's model says what grown people's shapes have in common and how they
differ. It does not say what is older, heavier or longer in the nose, and
MakeHuman's does. So MakeHuman's figure is laid over the scans' one, once, and
its sliders are carried over: a point of the scans' moves as the place on
MakeHuman's under it does. What the scans know better, they say:

- the shape itself, the hands, the ears, the lids and the teeth;
- how a woman's head differs from a man's, and one ancestry's from another's;
- the expressions, under the names MakeHuman's have;
- how one person differs from the next, which MakeHuman's has nothing of.

And it is a mannequin in a suit, as the other is: smoothed over where a dressed
figure does not show, its cloth standing off the skin, and nothing else is kept
of what the cloth covers. Their feet are scanned without toes, and are dressed.

The file is as `human.bin` is, with the arrays that name themselves `modes_*`
more. `src/blob.rs` reads both. Needs numpy and scipy, and about two minutes.
"""

import json
import os
import runpy
import sys
import tempfile
import zlib
from collections import defaultdict

import numpy as np
from scipy import ndimage, sparse
from scipy.interpolate import PchipInterpolator
from scipy.optimize import least_squares
from scipy.sparse.csgraph import connected_components
from scipy.sparse.linalg import splu
from scipy.spatial import cKDTree

MAKEHUMAN, GNM, OUT = sys.argv[1:4]
FLIP = np.array([-1.0, 1.0, 1.0])

# --- reading -----------------------------------------------------------------

# MakeHuman's as the other builder leaves it: this one goes on from there.
with tempfile.TemporaryDirectory() as spare:
    tool = os.path.join(os.path.dirname(os.path.abspath(__file__)), "build_data.py")
    sys.argv = [tool, MAKEHUMAN, os.path.join(spare, "human.bin")]
    M = runpy.run_path(tool)
    m_sliders = {
        name: [sum((M["target"](s) for s in side), np.zeros((M["ALL"], 3))) for side in ends]
        for name, ends in M["SLIDERS"].items()
    }
    m_sliders = {
        name: [M["shape"](x).astype(np.float32) for x in ends] for name, ends in m_sliders.items()
    }
m_quads, m_part, m_weights, m_bones = M["quads"], M["part"], M["weights"], M["bones"]
m_macro, KEYS = M["macro"], M["keys"]
m_count = len(M["kept"])
m_shape = M["face_shape"]
m_masks = dict(zip(M["MASKS"], M["drawn"]))
BONES = [b["name"] for b in m_bones]
KEY = {tuple(k): i for i, k in enumerate(KEYS)}

body = np.load(os.path.join(GNM, "gnm_body.npz"))
head = np.load(os.path.join(GNM, "gnm_head.npz"))
openxr = np.load(os.path.join(GNM, "gnm_openxr_head.npz"))
decoder = np.load(os.path.join(GNM, "identity_decoder_model.npz"))


def turn(a):
    """Theirs is Y up, facing +Z; Kreate's is Z up, facing -Y."""
    return np.stack([a[..., 0], -a[..., 2], a[..., 1]], -1).astype(float)


group = dict(zip(map(str, body["vertex_group_names"]), body["vertex_groups"] > 0))
quads, quad_uvs, mirror = body["quads"], body["quad_uvs"], body["mirror_indices"]
count = len(mirror)
sym = lambda a: (a + a[..., mirror, :] * FLIP) / 2
rest = sym(turn(body["template_vertex_positions"]))
joint_names = [str(x) for x in body["joint_names"]]
regressor = body["joint_regressor"].astype(float)
joints = regressor @ rest
JOINT = {name: i for i, name in enumerate(joint_names)}


# --- small geometry ----------------------------------------------------------


def triangles(q):
    return np.concatenate([q[:, [0, 1, 2]], q[:, [0, 2, 3]]])


def normals(p, q):
    t = triangles(q)
    n = np.cross(p[t[:, 1]] - p[t[:, 0]], p[t[:, 2]] - p[t[:, 0]])
    out = np.zeros_like(p)
    for k in range(3):
        np.add.at(out, t[:, k], n)
    return out / np.maximum(np.linalg.norm(out, axis=1, keepdims=True), 1e-12)


def unit(v):
    return v / np.linalg.norm(v, axis=-1, keepdims=True)


def turning(a, b):
    """The shortest turn that takes the way of `a` to the way of `b`."""
    a, b = unit(a), unit(b)
    v = np.cross(a, b)
    k = np.array([[0, -v[2], v[1]], [v[2], 0, -v[0]], [-v[1], v[0], 0]])
    return np.eye(3) + k + k @ k / (1 + a @ b)


def edges_of(q):
    e = np.concatenate([q[:, [k, (k + 1) % 4]] for k in range(4)])
    return np.unique(np.sort(e, 1), axis=0)


def neighbours(e, n):
    ends = (np.r_[e[:, 0], e[:, 1]], np.r_[e[:, 1], e[:, 0]])
    return sparse.coo_matrix((np.ones(len(e) * 2), ends), (n, n)).tocsr()


def smooth_step(t):
    t = np.clip(t, 0, 1)
    return t * t * (3 - 2 * t)


def points_of(q, n):
    return np.isin(np.arange(n), q.ravel())


# --- the head's points among the body's --------------------------------------


def head_among_body():
    """Which of the body's points each of the head file's is.

    The two files have the same head in another order. Points whose expressions
    are the same and nobody else's are the same; the rest are found from those
    along the faces, and what hangs loose, the eyes, teeth and tongue, by shape.
    """
    ours = np.nonzero(group["head"])[0]
    moves = lambda b: b.transpose(1, 0, 2).reshape(b.shape[1], -1)
    in_body, in_head = moves(body["expression_basis"][:, ours]), moves(head["expression_basis"])
    said = defaultdict(list)
    key = lambda r: np.round(r[:200] * 1e5).astype(np.int32).tobytes()
    for i, r in enumerate(in_body):
        if np.abs(r).max() > 1e-4:
            said[key(r)].append(i)
    same = -np.ones(len(ours), int)
    for i, r in enumerate(in_head):
        alike = said.get(key(r), []) if np.abs(r).max() > 1e-4 else []
        if len(alike) == 1:
            same[i] = alike[0]
    place = -np.ones(count, int)
    place[ours] = np.arange(len(ours))
    theirs = place[quads]
    theirs = theirs[(theirs >= 0).all(1)]

    def across(q):
        out = {}
        for f in q:
            for k in range(4):
                out[(f[k], f[(k + 1) % 4])] = (f[(k + 2) % 4], f[(k + 3) % 4])
        return out

    of_head, of_body = across(head["quads"]), across(theirs)
    todo = [e for e in of_head if same[e[0]] >= 0 and same[e[1]] >= 0]
    seen = set()
    while todo:
        e = todo.pop()
        if e in seen:
            continue
        seen.add(e)
        for v, w in zip(of_head[e], of_body[(same[e[0]], same[e[1]])]):
            assert same[v] in (-1, w), "the two heads do not agree"
            same[v] = w
        f = e + of_head[e]
        for k in range(4):
            for n in ((f[k], f[(k + 1) % 4]), (f[(k + 1) % 4], f[k])):
                if n in of_head and n not in seen:
                    todo.append(n)
    head_group = dict(zip(map(str, head["vertex_group_names"]), head["vertex_groups"] > 0))
    for name in ("left_eye", "right_eye", "upper_teeth_and_gums", "lower_teeth_and_gums", "tongue"):
        b, h = np.nonzero(group[name][ours])[0], np.nonzero(head_group[name])[0]
        to = body["template_vertex_positions"][ours][b]
        a = head["template_vertex_positions"][h]
        a = a - a.mean(0)
        q, tree = a + to.mean(0), cKDTree(to)
        for _ in range(30):
            t = to[tree.query(q)[1]]
            u, s, v = np.linalg.svd(a.T @ (t - t.mean(0)))
            q = a @ (u @ v) * (s.sum() / (a**2).sum()) + t.mean(0)
        same[h] = b[tree.query(q)[1]]
    assert len(set(same)) == len(same)
    assert np.abs(in_head - in_body[same]).max() < 1e-5
    return ours[same]


HEAD = head_among_body()

# --- MakeHuman's figure laid over the scans' ---------------------------------

# As tall as the one is to the other.
GROWN = 1.708 / 1.659
SIDES = {"L": "left", "R": "right"}
CORE = {
    "Hips": ("hips", "spine_1"),
    "Spine": ("spine_1", "spine_3"),
    "Chest": ("spine_3", "neck"),
    "Neck": ("neck", "head"),
}
LIMB = {
    "Shoulder": ("shoulder", "arm"),
    "UpperArm": ("arm", "elbow"),
    "ForeArm": ("elbow", "hand"),
    "Hand": ("hand", "hand_middle_1"),
    "Thigh": ("leg", "knee"),
    "Shin": ("knee", "foot"),
    "Foot": ("foot", "toe_base"),
}


def joints_of(bone):
    """The scans' joints at the ends of a bone, those of them that have one."""
    if bone in CORE:
        return CORE[bone]
    if bone == "Head":
        return ("head", None)
    base, side = bone.split(".")
    side = SIDES[side]
    if base in LIMB:
        return tuple(f"{side}_{j}" for j in LIMB[base])
    if base == "Toe":
        return (f"{side}_toe_base", None)
    finger, n = base[:-1].lower(), int(base[-1])
    return (f"{side}_hand_{finger}_{n}", f"{side}_hand_{finger}_{n + 1}")


m_mirror = M["mirror_kept"]
m_even = (m_shape + m_shape[m_mirror] * FLIP) / 2
m_eye = np.mean([m_even[m_count + e[k]] for e in M["eyes"] for k in ("front", "back")], 0)
eye = (joints[JOINT["left_eye"]] + joints[JOINT["right_eye"]]) / 2
m_skin = m_quads[np.isin(m_part, [0, 1])]
m_on_skin = points_of(m_skin, m_count)
m_uv = np.zeros((m_count, 2))
m_uv[m_quads.ravel()] = M["uvs"][M["corner_uv"].ravel()]


def m_mask(name):
    mask = m_masks[name]
    size = len(mask)
    at = lambda x: np.clip((x * size).astype(int), 0, size - 1)
    return mask[at(1 - m_uv[:, 1]), at(m_uv[:, 0])]


m_in_mouth = (m_mask("mouth") > 0.5) & m_on_skin


def posed():
    """MakeHuman's figure with each bone where the scans' is, and how it turns."""
    out, turns = np.zeros((m_count, 3)), []
    for i, bone in enumerate(m_bones):
        name = bone["name"]
        a, c = m_even[m_count + bone["head"]], m_even[m_count + bone["tail"]]
        if name.startswith("Hand"):
            middle = m_bones[BONES.index("Middle1." + name[-1])]
            c = m_even[m_count + middle["head"]]
        from_, to = (j and joints[JOINT[j]] for j in joints_of(name))
        turned, longer = np.eye(3), GROWN
        along = unit(c - a)
        if name == "Head":
            # By the eyes rather than by a joint nobody sees.
            a, from_, longer, along = m_eye, eye, 1.03, np.array([0, 0, 1.0])
        elif to is not None:
            longer = np.linalg.norm(to - from_) / np.linalg.norm(c - a)
            if name not in CORE:
                turned = turning(c - a, to - from_)
        # As long as the bone is there, and across it as large as the figure.
        size = np.eye(3) * GROWN + (longer - GROWN) * np.outer(along, along)
        out += m_weights[:, i : i + 1] * ((m_even[:m_count] - a) @ (turned @ size).T + from_)
        turns.append(turned)
    return out, np.array(turns)


start, TURNS = posed()

# Landmarks, in mm from between the eyes: the scans' and MakeHuman's. First
# those seen from the front, (across, up), then those from the left, (back, up).
LIDS = [(43.5, 27.5), (40, 30.3), (36, 32), (31, 32.7), (26, 31.5), (22, 29), (20.5, 27)]
LIDS += [(21, 26), (26, 25), (32, 24.5), (38, 25.4), (42, 26.8)]
M_LIDS = [(42, 29), (39, 31), (35, 32.2), (31, 32.6), (26, 31.8), (21.5, 29.5), (19.3, 27.3)]
M_LIDS += [(21, 25.7), (25, 25), (30, 24.8), (36, 25.4), (40, 27)]


def outwards(ring, middle):
    ring = np.array(ring, float)
    return ring + unit(ring - middle)


FRONT = list(zip(outwards(LIDS, (32, 28.5)), outwards(M_LIDS, (30.5, 28.5))))
FRONT += [
    # The corners of the eye; the edges of the lips and the line between them.
    ((46.5, 27), (44.5, 28)),
    ((17.5, 26.5), (15.3, 26.5)),
    ((0, -31.2), (0, -26.7)),
    ((7, -30.7), (7, -26.2)),
    ((14, -33.5), (13.5, -28.2)),
    ((20, -38), (19, -33)),
    ((24.8, -42.6), (22.8, -38.2)),
    ((0, -51.5), (0, -49.8)),
    ((8, -51), (8, -49.3)),
    ((15, -49), (14, -46.6)),
    ((20, -46), (19, -42.6)),
    ((0, -39.8), (0, -36.4)),
    ((10, -39.5), (9.5, -35.9)),
    ((19, -41), (17.8, -36.8)),
    ((0, -41.6), (0, -38.2)),
    ((10, -41.4), (9.5, -37.6)),
    ((19, -42.9), (17.8, -39)),
    # The nose.
    ((0, -6), (0, -6)),
    ((18.3, -9.5), (16.8, -7.5)),
    ((0, -17), (0, -16.2)),
    ((5, -15), (4.8, -14.4)),
]
FRONT = [((a, b - 30), (c, d - 30)) for (a, b), (c, d) in FRONT]
FRONT += [((0, -98), (0, -94)), ((0, -90), (0, -86))]
# The ear.
LEFT = [((14, -1), (5, 5)), ((27, -22), (19.5, -13)), ((22, -40), (13, -32))]
LEFT += [((-5, -61), (-3, -47)), ((12, -14), (5, -3)), ((0, -36), (-6, -32))]
LEFT += [((15, -28), (10, -20)), ((-2, -12), (-9, -6))]
LEFT = [
    ((a + eye[1] * 1000 + 70, b), (c + m_eye[1] * 1000 + 70, d)) for (a, b), (c, d) in LEFT
]


def seen_at(p, n, may, left, across, up, middle):
    """The outermost point that is at a landmark as seen from its side."""
    from_side = (p[:, 1] if left else p[:, 0]) * 1000 - across
    off = np.hypot(from_side, (p[:, 2] - middle[2]) * 1000 - up)
    out = p[:, 0] if left else -p[:, 1]
    faces = n[:, 0] > 0.05 if left else n[:, 1] < -0.05
    c = np.nonzero(may & (off < 4) & faces)[0]
    if len(c) == 0:
        c = np.nonzero(may & (off < 8))[0]
    c = c[out[c] > out[c].max() - 0.012]
    return c[off[c].argmin()]


rest_normals = normals(rest, quads)
exterior = group["skin_exterior"]


def landmarks():
    mn = normals(m_even[:m_count], m_skin)
    m_may = m_on_skin & ~m_in_mouth & (m_even[:m_count, 2] > m_eye[2] - 0.15)
    may = exterior & (rest[:, 2] > eye[2] - 0.15)
    pairs = []
    for left, marks in ((False, FRONT), (True, LEFT)):
        for (a, b), (c, d) in marks:
            i = seen_at(rest, rest_normals, may, left, a, b, eye)
            k = seen_at(m_even[:m_count], mn, m_may, left, c, d, m_eye)
            pairs.append((k, i))
            if left or a > 0.5:
                pairs.append((m_mirror[k], mirror[i]))
    return np.array(pairs).T


def samples():
    """Places all over the scans' skin, and which way it faces there."""
    t = triangles(quads[exterior[quads].all(1)])
    shares = [[1, 0, 0], [0, 1, 0], [0, 0, 1], [1 / 3] * 3, [0.5, 0.5, 0], [0, 0.5, 0.5]]
    shares += [[0.5, 0, 0.5], [2 / 3, 1 / 6, 1 / 6], [1 / 6, 2 / 3, 1 / 6], [1 / 6, 1 / 6, 2 / 3]]
    at = lambda a: np.einsum("sk,tkc->tsc", np.array(shares), a[t]).reshape(-1, 3)
    return at(rest), unit(at(rest_normals))


def laid_over(start):
    """Bends MakeHuman's figure onto the scans' skin, less and less stiffly."""
    marks, marked = landmarks()
    places, facing = samples()
    e = edges_of(m_skin)
    near = neighbours(e, m_count)
    degree = np.maximum(np.asarray(near.sum(1)).ravel(), 1)
    bend = sparse.diags(1 / degree) @ near - sparse.identity(m_count)
    bend = (bend.T @ bend).tocsc()
    stretch = sparse.diags(degree) - near
    held = sparse.identity(m_count) * 1e-7
    # How much facing apart counts as being apart, in metres.
    way = 0.02
    tree = cKDTree(np.c_[places, facing * way])
    x = start.copy()
    steps = [(300, 0.06, 3), (300, 0.05, 3), (100, 0.04, 3), (100, 0.035, 3), (30, 0.03, 3)]
    steps += [(30, 0.025, 3), (10, 0.02, 3), (10, 0.02, 2), (3, 0.015, 2), (3, 0.012, 2)]
    steps += [(1, 0.01, 1), (1, 0.008, 1), (0.5, 0.008, 1), (0.5, 0.006, 1), (0.3, 0.006, 0.5)]
    steps += [(0.3, 0.006, 0.5)]
    for stiff, reach, mark in steps:
        n = normals(x, m_skin)
        _, i = tree.query(np.c_[x, n * way], workers=-1)
        to, to_n = places[i], facing[i]
        gap, agree = np.linalg.norm(to - x, axis=1), (n * to_n).sum(1)
        pull = np.where(m_on_skin & ~m_in_mouth & (gap < reach) & (agree > 0.6), agree**2, 0.0)
        # Along the surface it may slide.
        slide = 0.05
        each = np.einsum("vi,vj->vij", to_n, to_n) * (1 - slide) + np.eye(3) * slide
        each *= pull[:, None, None]
        there = np.einsum("vij,vj->vi", each, to - start)
        m, goal = np.zeros(m_count), np.zeros((m_count, 3))
        np.add.at(m, marks, mark)
        np.add.at(goal, marks, mark * rest[marked])
        each += m[:, None, None] * np.eye(3)
        there += goal - m[:, None] * start
        h = sparse.kron(bend * stiff + stretch * (stiff * 0.002) + held, sparse.identity(3))
        size = 3 * m_count
        h += sparse.bsr_matrix((each, np.arange(m_count), np.arange(m_count + 1)), (size, size))
        x = start + splu(h.tocsc()).solve(there.ravel()).reshape(-1, 3)
        x = (x + x[m_mirror[:m_count]] * FLIP) / 2
    off = np.linalg.norm(x[marks] - rest[marked], axis=1).mean() * 1000
    print("laid over: %.2f mm off, landmarks %.2f" % (gap[pull > 0].mean() * 1000, off))
    return x


laid = laid_over(start)


def shares_in(p, a, b, c):
    """The shares of its corners that the place of each triangle nearest `p` has."""
    ab, ac, ap = b - a, c - a, p - a
    dot = lambda x, y: (x * y).sum(1)
    d00, d01, d11, d20, d21 = dot(ab, ab), dot(ab, ac), dot(ac, ac), dot(ap, ab), dot(ap, ac)
    det = np.maximum(d00 * d11 - d01 * d01, 1e-18)
    v, w = (d11 * d20 - d01 * d21) / det, (d00 * d21 - d01 * d20) / det
    out = np.stack([1 - v - w, v, w], 1)
    inside, best = (out >= 0).all(1), np.full(len(p), 1e9)
    for start, end, i, j in ((a, b, 0, 1), (b, c, 1, 2), (c, a, 2, 0)):
        e = end - start
        t = np.clip(dot(p - start, e) / np.maximum(dot(e, e), 1e-18), 0, 1)
        off = np.linalg.norm(p - (start + t[:, None] * e), axis=1)
        nearer = ~inside & (off < best)
        best[nearer] = off[nearer]
        z = np.zeros((len(p), 3))
        z[:, i], z[:, j] = 1 - t, t
        out[nearer] = z[nearer]
    return out


def under(p, n, q, way=0.02, tries=12):
    """For each point the nearest place on MakeHuman's that faces its way: the
    three points round it and their shares."""
    t, mn = triangles(q), normals(laid, m_skin)
    facing = mn[t].mean(1)
    facing /= np.maximum(np.linalg.norm(facing, axis=1, keepdims=True), 1e-9)
    _, near = cKDTree(np.c_[laid[t].mean(1), facing * way]).query(
        np.c_[p, n * way], k=tries, workers=-1
    )
    best, corners, shares = np.full(len(p), 1e9), np.zeros((len(p), 3), int), np.zeros((len(p), 3))
    for j in range(tries):
        c = t[near[:, j]]
        w = shares_in(p, *(laid[c[:, k]] for k in range(3)))
        off = np.linalg.norm(p - np.einsum("vk,vkc->vc", w, laid[c]), axis=1)
        there = np.einsum("vk,vkc->vc", w, mn[c])
        there /= np.maximum(np.linalg.norm(there, axis=1, keepdims=True), 1e-9)
        score = off + way * 0.5 * np.linalg.norm(there - n, axis=1)
        nearer = score < best
        best[nearer], corners[nearer], shares[nearer] = score[nearer], c[nearer], w[nearer]
    return corners, shares


skin = group["skin"]
in_mouth, in_lids = group["mouth_sock"], group["eye_sockets"]
outer = skin & ~in_mouth & ~in_lids

in_socket = np.zeros(m_count, bool)
for e in M["eyes"]:
    a, c = m_shape[m_count + e["front"]], m_shape[m_count + e["back"]]
    r = np.linalg.norm(a - c) / 2 / (14.665 / 14.955)
    in_socket |= np.linalg.norm(m_shape[:m_count] - (a + c) / 2, axis=1) < r + 0.0006
in_socket &= m_on_skin
m_outside = m_skin[~m_in_mouth[m_skin].any(1) & ~in_socket[m_skin].all(1)]
# The inside of the nose has none under it, and goes with what is round it.
known = np.nonzero(outer & exterior)[0]
CORNERS, SHARES = under(rest[known], rest_normals[known], m_outside)

# --- carrying a move over ----------------------------------------------------

edges = edges_of(quads)
near = neighbours(edges, count)
degree = np.asarray(near.sum(1)).ravel()
laplace = (sparse.diags(1 / degree) @ near - sparse.identity(count)).tocsr()
on_skin = np.nonzero(skin)[0]
skin_laplace = laplace[on_skin]


def next_to(mask):
    return near @ mask.astype(float) > 0


def away(mask, most):
    """How many edges from `mask` each point is, 99 from `most` on."""
    out, seen, at = np.full(count, 99.0), mask.copy(), mask
    out[mask] = 0
    for r in range(1, most):
        at = next_to(at) & ~seen
        out[at] = r
        seen |= at
    return out


carry = sparse.coo_matrix(
    (SHARES.ravel(), (np.repeat(known, 3), CORNERS.ravel())), (count, m_count)
).tocsr()
is_known = np.isin(np.arange(count), known)
# Smoothed a little, for MakeHuman's triangles are larger; and the insides of
# the mouth, the nose and the lids go with what is round them.
settle = splu(
    (
        sparse.diags(is_known + (~skin) * 1.0)
        + skin_laplace.T @ skin_laplace
        + sparse.diags((skin & ~is_known) * 1e-9)
    ).tocsc()
)

TEETH = [
    ("upper", group["upper_teeth_and_gums"]),
    ("lower", group["lower_teeth_and_gums"]),
    ("tongue", group["tongue"]),
]


def m_teeth():
    """MakeHuman's two rows of teeth, and its tongue."""
    q = m_quads[m_part == 3]
    _, piece = connected_components(neighbours(edges_of(q), m_count), False)
    teeth = points_of(q, m_count)
    high = {p: m_shape[:m_count][piece == p][:, 2].mean() for p in set(piece[teeth])}
    split = np.mean([min(high.values()), max(high.values())])
    up = np.array([high.get(p, 0) for p in piece]) > split
    tongue = points_of(m_quads[m_part == 2], m_count)
    return {"upper": teeth & up, "lower": teeth & ~up, "tongue": tongue}


def rows_of_teeth():
    """For each, how its move is read off MakeHuman's points and written on the
    scans': as a shift, a turn and a growth of the whole, for the points are not
    the same teeth's."""
    theirs, out = m_teeth(), []
    for name, mask in TEETH:
        m = np.nonzero(theirs[name])[0]
        p, q = m_shape[m], rest[mask]
        front = lambda x: np.array([0, x[:, 1].min(), x[:, 2].mean()])
        size = p.std(0).max()
        read = np.linalg.pinv(np.c_[(p - front(p)) / size, np.ones(len(p))], rcond=0.05)
        out.append((np.nonzero(mask)[0], m, read, np.c_[(q - front(q)) / size, np.ones(len(q))]))
    return out


ROWS = rows_of_teeth()


def eyeballs():
    """The scans' eyes as balls, each with MakeHuman's beside it."""
    out = []
    for side, theirs in zip(("left_eye", "right_eye"), M["eyes"]):
        outside = np.nonzero(group[side] & group["eye_exteriors"])[0]
        p, c = rest[outside], joints[JOINT[side]]
        r = np.linalg.norm(p - c, axis=1)
        white = p[r < np.quantile(r, 0.5) + 2e-4]
        ball = least_squares(
            lambda x: np.linalg.norm(white - x[:3], axis=1) - x[3], np.r_[c, np.median(r)]
        ).x
        ahead = unit(rest[group[side] & group["irises"]].mean(0) - ball[:3])
        out.append(
            dict(
                points=np.nonzero(group[side])[0],
                outside=outside,
                middle=ball[:3],
                radius=ball[3],
                ahead=ahead,
                theirs=(theirs["front"], theirs["back"]),
            )
        )
    return out


EYES = eyeballs()
# `src/eyes.rs` is told where the rings at an eye's front and back are, which is
# a little within the ball.
RING = 14.665 / 14.955

m_heads = np.array([b["head"] for b in m_bones])
m_parent = [BONES.index(b["parent"]) if b["parent"] else -1 for b in m_bones]
turned = np.einsum("vb,bij->vij", m_weights, TURNS)


def carried(d):
    """A move of MakeHuman's points, with those of its joints and eyes after
    them, as one of the scans'."""
    d = d.astype(float)
    # The two stand differently: each bone's own move is turned as the bone is,
    # and what the bones before it have moved is carried down to it.
    joint = d[m_count + m_heads]
    to = np.zeros_like(joint)
    for i, p in enumerate(m_parent):
        own = GROWN * joint[i]
        to[i] = own if p < 0 else to[p] + GROWN * TURNS[p] @ (joint[i] - joint[p])
    moved = GROWN * np.einsum("vij,vj->vi", turned, d[:m_count])
    moved += m_weights @ (to - GROWN * np.einsum("bij,bj->bi", TURNS, joint))
    out = settle.solve(is_known[:, None] * (carry @ moved))
    for points, theirs, read, write in ROWS:
        all_ = moved[theirs].mean(0)
        out[points] = all_ + write @ (read @ (moved[theirs] - all_))
    for e in EYES:
        front, back = (d[m_count + i] * GROWN for i in e["theirs"])
        axis = m_shape[m_count + e["theirs"][0]] - m_shape[m_count + e["theirs"][1]]
        far = np.linalg.norm(axis)
        grows = (front - back) @ (axis / far) / far / GROWN
        out[e["points"]] = (front + back) / 2 + grows * (rest[e["points"]] - e["middle"])
    return out


# --- the suit ----------------------------------------------------------------


def sheets():
    """Which sheet of the skin's picture each face is on, the largest first."""
    q = np.nonzero(skin[quads].all(1))[0]
    at, ids = {}, np.zeros((len(q), 4), int)
    corner = np.round(quad_uvs * 4096).astype(int)
    for i, f in enumerate(q):
        for k in range(4):
            key = (int(quads[f, k]), int(corner[f, k, 0]), int(corner[f, k, 1]))
            ids[i, k] = at.setdefault(key, len(at))
    _, piece = connected_components(neighbours(edges_of(ids), len(at)), False)
    out = np.full(len(quads), -1)
    out[q] = piece[ids[:, 0]]
    return out, sorted(set(piece), key=lambda s: -(out == s).sum())


sheet, order = sheets()
ON_HEAD, ON_TORSO, HANDS, ARMS, LEGS, FEET, IN_MOUTH = (
    order[0],
    order[1],
    order[2:4],
    order[4:6],
    order[6:8],
    order[8:10],
    order[10],
)
suit = np.isin(sheet, [ON_TORSO, *ARMS, *LEGS, *FEET])
on_head = points_of(quads[sheet == ON_HEAD], count)
seam = points_of(quads[sheet == ON_TORSO], count) & on_head
# Four rings up the neck from where the head's sheet begins.
up_to = seam.copy()
for _ in range(4):
    ring = (sheet == ON_HEAD) & up_to[quads].any(1) & ~suit
    suit |= ring
    up_to |= points_of(quads[ring], count) & on_head
in_suit = points_of(quads[suit], count)
in_skin = points_of(quads[(sheet >= 0) & ~suit], count)
hem = in_suit & in_skin
collar = hem & on_head
covered = in_suit & ~hem


def loom():
    """What makes cloth of the skin under it: even all over, and taut over the
    places where MakeHuman's is smoothed over."""
    smooth = np.zeros(m_count)
    smooth[[M["kept_at"][v] for v in M["smooth"] if v in M["kept_at"]]] = 1
    over = np.zeros(count)
    over[known] = (SHARES * smooth[CORNERS]).sum(1)
    over = (over > 0.4) & covered
    for _ in range(2):
        over |= next_to(over)
    over &= covered
    bends = laplace[np.nonzero(covered | next_to(covered))[0]]
    taut = sparse.diags(over * 1.0) @ laplace
    e = edges[over[edges].any(1)]
    rows = np.r_[np.arange(len(e)), np.arange(len(e))]
    pulls = sparse.coo_matrix(
        (np.r_[np.ones(len(e)), -np.ones(len(e))], (rows, np.r_[e[:, 0], e[:, 1]])), (len(e), count)
    ).tocsr()
    follow = np.where(covered, np.where(over, 0.0, 1.0), 1e6)
    h = sparse.diags(follow) + 20.0 * (bends.T @ bends) + 0.3 * (taut.T @ taut)
    return splu((h + 0.02 * (pulls.T @ pulls)).tocsc()), follow


woven, follow = loom()


def clothed(a):
    out = woven.solve(follow[:, None] * a)
    out[~in_suit] = a[~in_suit]
    return out


def evener():
    """What makes a move an even one across the hems, whose line would show a
    corner in it, and on the feet, for MakeHuman's have toes and these none."""
    soft = lambda mask, k: np.clip(1 - away(mask, k) / k, 0, 1) ** 2
    feet = points_of(quads[np.isin(sheet, FEET)], count)
    loose = [soft(collar, 14) * 0.9995, soft(hem & ~on_head, 6) * 0.97, soft(feet, 5) * 0.99]
    loose = np.maximum.reduce(loose) * skin
    keep = np.where(skin, 1 - loose, 1.0)
    h = skin_laplace.T @ sparse.diags(loose[on_skin] * 3.0) @ skin_laplace
    return splu((sparse.diags(keep) + h).tocsc()), keep


evens, keeps = evener()
# The collar itself goes as one ring: shifted, leant and stretched, no more.
round_collar = np.nonzero(skin & (away(collar, 4) < 4))[0]
in_ring = np.c_[(rest - rest[round_collar].mean(0)) / 0.05, np.ones(count)]
read_ring = np.linalg.pinv(in_ring[round_collar])
by_collar = (smooth_step(1.25 - away(collar, 14) / 12) * skin)[:, None]


def even(a):
    a = a + by_collar * (in_ring @ (read_ring @ a[round_collar]) - a)
    out = evens.solve(keeps[:, None] * a)
    out[~skin] = a[~skin]
    return out


# --- the heads of each sex and ancestry --------------------------------------


def typical(sex, ancestry, draws):
    """The middle of the heads Google's sampler draws of a sex and an ancestry:
    how much of each of the head's shapes it has."""
    said = np.zeros((len(draws), 6), np.float32)
    said[:, sex] = said[:, 2 + ancestry] = 1
    x = np.concatenate([draws, said], 1).astype(np.float32)
    layers = sum(name.startswith("kernel_") for name in decoder.files)
    for i in range(layers):
        x = x @ decoder[f"kernel_{i}"] + decoder[f"bias_{i}"]
        if i + 1 < layers and decoder["activations"][i] == "relu":
            x = np.maximum(x, 0)
    return x.mean(0)


def head_moves(of_head):
    out = np.zeros((count, 3))
    out[HEAD] = turn(of_head)
    return out


rng = np.random.default_rng(1)
TYPICAL = {(s, r): typical(s, r, rng.normal(size=(4000, 64))) for s in (0, 1) for r in range(4)}
# Kreate's African, Asian and European by the sampler's numbers.
ANCESTRY = [3, 1, 2]
heads = {
    (r, s): sym(head_moves(np.tensordot(TYPICAL[s, ANCESTRY[r]], head["vertex_identity_basis"], 1)))
    for r in range(3)
    for s in (0, 1)
}
middle_head = sum(heads.values()) / 6
by_sex = sum(heads[r, 1] - heads[r, 0] for r in range(3)) / 6
by_ancestry = [(heads[r, 0] + heads[r, 1]) / 2 - middle_head for r in range(3)]


def head_of(ancestry, sex):
    """The middle of a class is of nobody in particular, and flatter than any of
    them: told apart a little more, a woman's is a woman's."""
    way = 1 if sex else -1
    both = heads[ancestry, sex] - middle_head - by_ancestry[ancestry] - by_sex * way
    return 1.4 * by_ancestry[ancestry] + 1.7 * by_sex * way + both


# How much of a point is the head's, the rest being the body's: between them is
# the neck, from the seam to the chin.
rings = np.full(count, 0.0)
seen, at, r = seam | ~on_head, seam, 0
while at.any():
    rings[at] = r
    r += 1
    at = on_head & next_to(at) & ~seen
    seen = seen | at
of_head = np.where(on_head, smooth_step((rings - 6) / 20), 0.0)
for part in ("eyes", "teeth", "gums", "tongue", "mouth_sock", "eye_sockets"):
    of_head[group[part]] = 1.0
join = of_head * (1 - of_head) / (of_head * (1 - of_head)).sum()
of_head = of_head[:, None]


def worn(on_body, on_its_head):
    """A move of the head on a move of the body: it goes where its neck does."""
    follows = join @ (on_body - on_its_head)
    return (1 - of_head) * on_body + of_head * (on_its_head + follows)


base = rest + worn(np.zeros((count, 3)), middle_head)

# --- the whole-body shapes ---------------------------------------------------

m_of = lambda *key: m_macro[KEY[key]]
m_young = np.mean([m_of(0, r, s, 2) for r in range(3) for s in (0, 1)], 0)
m_plain = np.mean([m_of(1, s, 2, 1, 1) for s in (0, 1)], 0)


def whole_shape(key):
    m = m_of(*key)
    if key[0] == 0:
        _, r, s, age = key
        on_its_head = head_of(r, s)
        if age == 3:
            on_its_head = on_its_head + carried(m - m_of(0, r, s, 2))
        return worn(carried(m - m_young), on_its_head)
    if key[0] == 1:
        return worn(carried(m - m_plain), carried(m - m_of(1, key[1], 2, 1, 1)))
    return carried(m)


def grown(key):
    """Nobody who was scanned was a child: the young's shape for one."""
    key = list(key)
    at = 3 if key[0] == 0 else 2
    key[at] = max(key[at], 2)
    return tuple(key)


shapes = {k: whole_shape(k) for k in sorted({grown(k) for k in KEYS})}

# --- what is kept ------------------------------------------------------------


def plain_weave():
    """Cloth is woven alike all over, and the body's net has finer pieces let
    into it on the chest and the belly: a square with a ring or two of faces
    round it, five edges meeting at the ring's corners and three at the
    square's. Each ring is drawn out to what is round it. Returns the point
    that each one goes to."""
    torso = quads[sheet == ON_TORSO]
    faces_at = defaultdict(list)
    for f in torso.tolist():
        for v in f:
            faces_at[v].append(f)
    plain = covered & ~on_head & (points_of(torso, count))
    goes, found = np.arange(count), []

    def straight_on(v, w):
        beside = {x for f in faces_at[w] if v in f for x in f}
        return next(x for x in near[w].indices if x not in beside)

    for v in np.nonzero(plain & (degree == 5))[0]:
        for w in near[v].indices:
            way = [v, w]
            if plain[w] and degree[w] == 4:
                way.append(straight_on(v, w))
            if plain[way[-1]] and degree[way[-1]] == 3:
                found += zip(way, way[1:])
    while found:
        outer, inner = found.pop()
        if goes[inner] != inner:
            assert goes[inner] == outer
            continue
        goes[inner] = outer
        # The face's other end goes with it, and so all round the ring.
        for f in faces_at[inner]:
            if outer in f:
                k = f.index(outer)
                side = 1 if f[(k + 1) % 4] != inner else -1
                found.append((f[(k + side) % 4], f[(k + 2) % 4]))
    while (goes[goes] != goes).any():
        goes = goes[goes]
    assert (goes[mirror] == mirror[goes]).all()
    print("woven plain:", (goes != np.arange(count)).sum(), "points fewer")
    return goes


goes = plain_weave()
drawn_out = goes != np.arange(count)
keep = skin & ~drawn_out | group["teeth"] | group["gums"] | group["tongue"]
keep = np.nonzero(keep)[0]
kept_at = -np.ones(count, int)
kept_at[keep] = np.arange(len(keep))

dressed = clothed(base)
cloth_normals = normals(dressed, quads)
mean_round = sparse.diags(1 / degree) @ near
for _ in range(6):
    cloth_normals = np.where(
        in_suit[:, None], 0.5 * cloth_normals + 0.5 * (mean_round @ cloth_normals), cloth_normals
    )
cloth_normals /= np.maximum(np.linalg.norm(cloth_normals, axis=1, keepdims=True), 1e-9)
stands_off = np.where(in_suit[:, None], cloth_normals * 0.0045, 0.0)
# And the skin goes in under the cloth's edge.
for v in np.nonzero(skin & ~in_suit & next_to(hem))[0]:
    edge = [w for w in near[v].indices if hem[w]]
    stands_off[v] = 0.8 * (dressed[edge].mean(0) - dressed[v])
dressed += stands_off

# Lashes, from the third ring of points out from the eyeball: a strip a lid,
# hairs drawn on it.
ALONG, ACROSS = 24, 5


def lashes():
    """The left eye's: points, the two points each grows from with their shares,
    faces, and places in their picture."""
    middle = EYES[0]["middle"]
    close = np.linalg.norm(rest - middle, axis=1) < 0.04
    loop, seen = outer & next_to(in_lids) & close, in_lids & close
    for _ in range(2):
        seen = seen | loop
        loop = outer & next_to(loop) & ~seen
    loop = np.nonzero(loop)[0]
    x, z = base[loop][:, 0], base[loop][:, 2]
    loop = loop[np.argsort(np.arctan2(z - (middle[2] - 0.0015), x - (x.min() + x.max()) / 2))]
    x, n = base[loop][:, 0], len(loop)
    inner, outer_ = x.argmin(), x.argmax()
    upper = [loop[(outer_ + i) % n] for i in range((inner - outer_) % n + 1)][::-1]
    lower = [loop[(inner + i) % n] for i in range((outer_ - inner) % n + 1)]
    points, ends, shares, faces, uvs = [], [], [], [], []
    for up, path in ((True, upper), (False, lower)):
        p = base[path]
        far = np.r_[0, np.cumsum(np.linalg.norm(np.diff(p, axis=0), axis=1))]
        far /= far[-1]
        first, last = (0.10, 0.99) if up else (0.18, 0.96)
        start = len(points)
        for i in range(ALONG + 1):
            u = i / ALONG
            at = first + (last - first) * u
            j = min(np.searchsorted(far, at, "right") - 1, len(far) - 2)
            f = (at - far[j]) / (far[j + 1] - far[j])
            root = p[j] * (1 - f) + p[j + 1] * f
            out, along = unit(root - middle), unit(p[min(j + 2, len(p) - 1)] - p[max(j - 1, 0)])
            lift = unit(np.cross(along, out))
            lift = lift * np.sign(lift[2]) if abs(lift[2]) > 0.05 else lift
            lift = lift if up else -lift
            # Longest past the middle, fanning out to both ends.
            long = 0.0050 + 0.0036 * np.sin(np.pi * min(1, 0.18 + 0.62 * u))
            long *= (1 if up else 0.52) * (0.55 + 0.45 * min(1, u * 5))
            point = root.copy()
            for k in range(ACROSS):
                t = k / (ACROSS - 1)
                a = np.radians(-22 + 88 * t if up else -5 + 55 * t)
                if k:
                    curl = out * np.cos(a) + lift * np.sin(a) + along * (u - 0.42) * 0.75
                    point = point + long / (ACROSS - 1) * curl
                points.append(point.copy())
                ends.append((path[j], path[j + 1]))
                shares.append((1 - f, f))
        place = lambda i, k: (
            0.01 + 0.98 * i / ALONG,
            0.5 + 0.49 * k / (ACROSS - 1) * (1 if up else -1),
        )
        for i in range(ALONG):
            for k in range(ACROSS - 1):
                a = start + i * ACROSS + k
                face = [a, a + 1, a + ACROSS + 1, a + ACROSS]
                uv = [place(i, k), place(i, k + 1), place(i + 1, k + 1), place(i + 1, k)]
                faces.append(face[::-1] if up else face)
                uvs.append(uv[::-1] if up else uv)
    return [np.array(a) for a in (points, ends, shares, faces, uvs)]


lash_points, lash_ends, lash_shares, lash_faces, lash_uvs = lashes()
one_eyes = len(lash_points)


def lash_moves(a, turns):
    """The lashes' share of a move: where their roots go and, of the eyes'
    expressions, the way the lid turns."""
    out = []
    for k, e in enumerate(EYES):
        ends = lash_ends if k == 0 else mirror[lash_ends]
        d = (a[ends] * lash_shares[..., None]).sum(1)
        if turns:
            roots = (base[ends] * lash_shares[..., None]).sum(1)
            points = lash_points if k == 0 else lash_points * FLIP
            for v in range(one_eyes):
                arm = roots[v] - e["middle"]
                d[v] += (turning(arm, arm + d[v]) - np.eye(3)) @ (points[v] - roots[v])
        out.append(d)
    return np.concatenate(out)


# Points that are no part of the mesh but move with it: where the joints are,
# and the eyeballs' fronts and backs.
extra, extra_index = [], {}


def extra_point(name, row):
    if name not in extra_index:
        extra_index[name] = len(extra)
        extra.append(row)
    return extra_index[name]


def mean_of(points):
    row = np.zeros(count)
    row[points] = 1 / len(points)
    return row


def bone_ends(bone):
    start, end = joints_of(bone)
    ends = [(start, regressor[JOINT[start]])]
    if end:
        return ends + [(end, regressor[JOINT[end]])]
    if bone == "Head":
        crown = on_head & (rest[:, 2] > rest[:, 2].max() - 0.004)
        return ends + [("crown", mean_of(np.nonzero(crown)[0]))]
    side = 1 if bone.endswith("L") else -1
    foot = points_of(quads[np.isin(sheet, FEET)], count) & (rest[:, 0] * side > 0)
    foot = np.nonzero(foot)[0]
    tip = foot[np.argsort(rest[foot, 1])[:12]]
    return ends + [(start.replace("base", "tip"), mean_of(tip))]


bones = []
for b in m_bones:
    a, c = (extra_point(*e) for e in bone_ends(b["name"]))
    bones.append({"name": b["name"], "parent": b["parent"], "head": a, "tail": c})
extra = np.array(extra)
eyes = [{"front": len(extra) + 2 * k, "back": len(extra) + 2 * k + 1} for k in (0, 1)]
points = len(keep) + 2 * one_eyes
print(points, "points kept,", len(extra) + 4, "more for joints and eyes")


def kept(a, turns=False, hems=True):
    """What is kept of a move of the scans' points."""
    a = even(a) if hems else a
    ends = []
    for e in EYES:
        # An eyeball's own move and growth.
        p, d = rest[e["outside"]] - e["middle"], a[e["outside"]]
        pm, dm = p.mean(0), d.mean(0)
        grows = ((p - pm) * (d - dm)).sum() / ((p - pm) ** 2).sum()
        far = e["ahead"] * e["radius"] * grows * RING
        ends += [dm - grows * pm + far, dm - grows * pm - far]
    return np.concatenate([clothed(a)[keep], lash_moves(a, turns), extra @ a, np.array(ends)])


def kept_base():
    d = base - rest
    ends = []
    for e in EYES:
        p, m = rest[e["outside"]] - e["middle"], d[e["outside"]]
        pm, dm = p.mean(0), m.mean(0)
        grows = ((p - pm) * (m - dm)).sum() / ((p - pm) ** 2).sum()
        middle = e["middle"] + dm - grows * pm
        far = e["ahead"] * e["radius"] * (1 + grows) * RING
        ends += [middle + far, middle - far]
    both = [lash_points, lash_points * FLIP]
    return np.concatenate([dressed[keep], *both, extra @ base, np.array(ends)])


other_side = lambda s: s.replace("left", "@").replace("right", "left").replace("@", "right")
names = {i: name for name, i in extra_index.items()}
kept_mirror = np.concatenate(
    [
        kept_at[mirror[keep]],
        len(keep) + one_eyes + np.arange(one_eyes),
        len(keep) + np.arange(one_eyes),
        [points + extra_index[other_side(names[i])] for i in range(len(extra))],
        [points + eyes[1 - k][end] for k in (0, 1) for end in ("front", "back")],
    ]
).astype(int)
kept_sym = lambda a: (a + a[kept_mirror] * FLIP) / 2

kept_shape = kept_sym(kept_base())
kept_macro = {k: kept_sym(kept(a)) for k, a in shapes.items()}
kept_macro = np.array([kept_macro[grown(k)] for k in KEYS])
kept_sliders = {}
for name, ends in m_sliders.items():
    ends = [kept(carried(x)) for x in ends]
    kept_sliders[name] = ends if name == "asymmetry" else [kept_sym(x) for x in ends]

# --- the expressions ---------------------------------------------------------

ARKIT = {
    "browInnerUp": ["inner_brow_raiser_l", "inner_brow_raiser_r"],
    "cheekPuff": ["cheek_puff_l", "cheek_puff_r"],
    "jawForward": ["jaw_thrust"],
    "jawLeft": ["jaw_sideways_left"],
    "jawRight": ["jaw_sideways_right"],
    "jawOpen": ["jaw_drop"],
    "mouthClose": ["lips_toward"],
    "mouthFunnel": [f"lip_funneler_{x}" for x in ("lb", "lt", "rb", "rt")],
    "mouthPucker": ["lip_pucker_l", "lip_pucker_r"],
    "mouthLeft": ["mouth_left"],
    "mouthRight": ["mouth_right"],
    "mouthRollLower": ["lip_suck_lb", "lip_suck_rb"],
    "mouthRollUpper": ["lip_suck_lt", "lip_suck_rt"],
    "mouthShrugLower": ["chin_raiser_b"],
    "mouthShrugUpper": ["chin_raiser_t"],
    "tongueOut": ["tongue_out"],
    "eyeLookOutLeft": ["eyes_look_left_l"],
    "eyeLookInLeft": ["eyes_look_right_l"],
    "eyeLookOutRight": ["eyes_look_right_r"],
    "eyeLookInRight": ["eyes_look_left_r"],
}
for name, theirs in {
    "browDown": "brow_lowerer",
    "browOuterUp": "outer_brow_raiser",
    "cheekSquint": "cheek_raiser",
    "eyeBlink": "eyes_closed",
    "eyeSquint": "lid_tightener",
    "eyeWide": "upper_lid_raiser",
    "eyeLookDown": "eyes_look_down",
    "eyeLookUp": "eyes_look_up",
    "mouthDimple": "dimpler",
    "mouthFrown": "lip_corner_depressor",
    "mouthLowerDown": "lower_lip_depressor",
    "mouthPress": "lip_pressor",
    "mouthSmile": "lip_corner_puller",
    "mouthStretch": "lip_stretcher",
    "mouthUpperUp": "upper_lip_raiser",
    "noseSneer": "nose_wrinkler",
}.items():
    ARKIT[name + "Left"], ARKIT[name + "Right"] = [theirs + "_l"], [theirs + "_r"]
EXPRESSIONS = M["EXPRESSIONS"]
assert sorted(ARKIT) == sorted(EXPRESSIONS)
pulls = dict(zip(map(str, openxr["expression_names"]), openxr["expression_basis"]))
kept_expressions = {
    name: kept(
        head_moves(sum(pulls[x] for x in theirs)), turns=name.startswith("eye"), hems=False
    )
    for name, theirs in ARKIT.items()
}

# --- how one person differs from the next ------------------------------------

BUILDS, SKELETONS, FACES = 8, 6, 48


def less(modes, said):
    """`modes` without what the shapes in `said` already say."""
    _, _, v = np.linalg.svd(said.reshape(len(said), -1), full_matrices=False)
    flat = modes.reshape(len(modes), -1)
    return (flat - (flat @ v.T) @ v).reshape(modes.shape)


def differences():
    names = [str(x) for x in body["identity_names"]]
    of = lambda kind: turn(
        body["vertex_identity_basis"][[i for i, n in enumerate(names) if n.startswith(kind)]]
    )
    faces = less(of("face_") * of_head, np.array([by_sex, by_ancestry[0], by_ancestry[1]]))
    # The face counts for more than the back of the head.
    counts = np.where(group["hockey_mask"], 1.0, 0.35)[:, None]
    u, _, _ = np.linalg.svd((faces * counts).reshape(len(faces), -1), full_matrices=False)
    faces = np.tensordot(u[:, :FACES].T, faces, 1)
    build = lambda *k: shapes[(1, *k)]
    sliders = [
        build(0, 2, 0, 1) - build(0, 2, 2, 1),
        build(0, 2, 1, 0) - build(0, 2, 1, 2),
        build(0, 2, 1, 1) - build(1, 2, 1, 1),
    ]
    builds = less(of("body_"), np.array(sliders))
    builds = builds[np.argsort(-(builds**2).sum((1, 2)))[:BUILDS]]
    frames = np.tensordot(body["skeletal_pca_mapping"].astype(float), of("skel_"), 1)[:SKELETONS]
    builds = np.concatenate([frames, builds])
    # A build is even, and a face is not.
    builds = np.array([kept_sym(kept(sym(x))) for x in builds])
    return builds, np.array([kept(x, hems=False) for x in faces])


kept_builds, kept_faces = differences()

# --- packing -----------------------------------------------------------------

arrays, chunks = [], []
KINDS = {"uint8": "u8", "int16": "i16", "uint16": "u16", "float32": "f32"}


def put(name, a):
    """Adds an array, its bytes sorted by place: they pack better so."""
    a = np.ascontiguousarray(a)
    raw = a.astype(a.dtype.newbyteorder("<")).tobytes()
    if a.itemsize > 1:
        raw = np.frombuffer(raw, np.uint8).reshape(-1, a.itemsize).T.tobytes()
    arrays.append({"name": name, "kind": KINDS[a.dtype.name], "count": int(a.size)})
    chunks.append(raw)


def fit16(a):
    a = np.rint(a)
    assert np.abs(a).max() < 32768
    return a.astype(np.int16)


half = np.nonzero(np.arange(len(kept_mirror)) <= kept_mirror)[0]
STEP, DETAIL_STEP, COMPONENTS = 4e-5, 2e-5, 80
flat = kept_macro[:, half].reshape(len(kept_macro), -1)
u, s, v = np.linalg.svd(flat, full_matrices=False)
most = np.abs(u[:, :COMPONENTS]).max(0)
mix = u[:, :COMPONENTS] / most
principal = np.rint(v[:COMPONENTS] * (s[:COMPONENTS] * most)[:, None] / STEP)
off = np.linalg.norm((mix @ principal * STEP - flat).reshape(len(flat), -1, 3), axis=2) * 1000
print("whole-body shapes: %.3f mm off, %.2f most" % (np.sqrt((off**2).mean()), off.max()))
fine = np.rint(kept_shape / 1e-5).astype(np.int64)
put("base_hi", fit16(fine >> 8))
put("base_lo", (fine & 255).astype(np.uint8))
put("mirror", kept_mirror.astype(np.uint16))
put("half", half.astype(np.uint16))
put("mix", mix.astype(np.float32))
put("shapes", fit16(principal.reshape(COMPONENTS, -1, 3).transpose(0, 2, 1)))

runs, moves, counts = [], [], []
sparse_moves = [a for slider in M["sliders"] for a in kept_sliders[slider["name"]]]
for a in sparse_moves + [kept_expressions[x] for x in EXPRESSIONS]:
    q = np.rint(a / DETAIL_STEP).astype(int)
    on = np.r_[False, np.abs(q).max(1) >= 1, False]
    ends = np.nonzero(on[1:] != on[:-1])[0].reshape(-1, 2)
    before = 0
    for start, end in ends:
        runs += [start - before, end - start]
        before = end
        moves.append(q[start:end])
    counts.append(len(ends))
put("sparse", np.array(counts, np.uint16))
put("runs", np.array(runs, np.uint16))
put("moves", fit16(np.concatenate(moves).T))
put("modes_body", fit16(kept_builds[:, half] / STEP).transpose(0, 2, 1))
moved = np.nonzero(np.abs(kept_faces).max((0, 2)) > 1e-6)[0]
put("mode_points", moved.astype(np.uint16))
put("modes_face", fit16(kept_faces[:, moved] / DETAIL_STEP).transpose(0, 2, 1))

# --- the faces, and their places in the pictures -----------------------------

SKIN, SUIT, MOUTH, TOOTH, LASH, LEFT_OUT = 0, 1, 2, 3, 4, 255
part = np.full(len(quads), LEFT_OUT)
part[sheet >= 0] = SKIN
part[suit] = SUIT
part[sheet == IN_MOUTH] = MOUTH
teeth = group["teeth"][quads].all(1)
part[(group["gums"] | group["teeth"])[quads].all(1) | group["tongue"][quads].all(1)] = MOUTH
part[teeth] = TOOTH
# The faces of the rings that were drawn out are gone, and those within have
# their corners on what was round them.
woven_quads, woven_uvs = goes[quads], quad_uvs.astype(float)
by_ring = drawn_out[quads].any(1)
ends = np.sort(woven_quads[by_ring], 1)
part[np.nonzero(by_ring)[0][(ends[:, 1:] == ends[:, :-1]).any(1)]] = LEFT_OUT
own_uv = {}
for f in np.nonzero(sheet == ON_TORSO)[0]:
    own_uv |= dict(zip(quads[f].tolist(), quad_uvs[f]))
for f, k in np.argwhere(drawn_out[quads]):
    woven_uvs[f, k] = own_uv[woven_quads[f, k]]

# The skin's picture is of the skin that shows: the head's sheet and the
# hands', larger, over where the rest was.
face_uvs = woven_uvs.copy()
for its, size, at in (
    ((sheet == ON_HEAD) & (part == SKIN), 1.63, [0.005, 0.235]),
    (sheet == HANDS[0], 1.15, [0.005, 0.012]),
    (sheet == HANDS[1], 1.15, [0.300, 0.012]),
):
    face_uvs[its] = (quad_uvs[its] - quad_uvs[its].reshape(-1, 2).min(0)) * size + at
order = np.nonzero(part != LEFT_OUT)[0]
order = order[np.argsort(part[order], kind="stable")]
left_lashes = len(keep) + lash_faces
kept_quads = np.concatenate(
    [kept_at[woven_quads[order]], left_lashes, (left_lashes + one_eyes)[:, ::-1]]
)
kept_uvs = np.concatenate([face_uvs[order], lash_uvs, lash_uvs[:, ::-1]])
kept_part = np.concatenate([part[order], np.full(2 * len(lash_faces), LASH)])
places, corner = np.unique(
    np.rint(np.clip(kept_uvs, 0, 1) * 65535).astype(int).reshape(-1, 2), axis=0, return_inverse=True
)
assert kept_quads.min() >= 0 and len(places) < 65536
put("quads", kept_quads.astype(np.uint16))
put("corner_uv", corner.astype(np.uint16))
put("uv", places.astype(np.uint16))
put("part", kept_part.astype(np.uint8))


def bone_weights():
    """The scans' weights on Kreate's bones, four a point."""
    of = {JOINT[j]: BONES.index(b) for b in BONES for j in joints_of(b)[:1]}
    of |= {JOINT["spine_2"]: BONES.index("Spine")}
    of |= {JOINT[s + "_eye"]: BONES.index("Head") for s in SIDES.values()}
    for letter, s in SIDES.items():
        for f in ("thumb", "index", "middle", "ring", "pinky"):
            of[JOINT[f"{s}_hand_{f}_4"]] = BONES.index(f"{f.capitalize()}3.{letter}")
    weights = np.zeros((count, len(BONES)))
    for joint in range(len(joint_names)):
        weights[:, of[joint]] += body["skinning_weights"][joint]
    lash = np.eye(len(BONES))[[BONES.index("Head")] * (2 * one_eyes)]
    weights = np.concatenate([weights[keep], lash])
    heaviest = np.argsort(-weights, axis=1)[:, :4]
    top = np.take_along_axis(weights, heaviest, 1)
    return heaviest, top / top.sum(1, keepdims=True)


heaviest, top = bone_weights()
put("bone", heaviest.astype(np.uint8).T)
put("weight", np.rint(top * 255).astype(np.uint8).T)

# --- the masks ---------------------------------------------------------------

MASK = 1024


def drawn_over(values):
    """Values of the points, over the skin's picture."""
    out = np.full((MASK, MASK, values.shape[1]), np.nan)
    skins = kept_part == SKIN
    for uv, q in zip(kept_uvs[skins], kept_quads[skins]):
        for tri in ([0, 1, 2], [0, 2, 3]):
            t = uv[tri] * [MASK, -MASK] + [0, MASK]
            det = (t[1, 0] - t[0, 0]) * (t[2, 1] - t[0, 1])
            det -= (t[2, 0] - t[0, 0]) * (t[1, 1] - t[0, 1])
            if abs(det) < 1e-9:
                continue
            x0, y0 = np.maximum(0, np.floor(t.min(0) - 1)).astype(int)
            x1, y1 = np.minimum(MASK, np.ceil(t.max(0) + 1)).astype(int)
            x, y = np.meshgrid(np.arange(x0, x1) + 0.5, np.arange(y0, y1) + 0.5)
            x, y = x - t[0, 0], y - t[0, 1]
            b = (x * (t[2, 1] - t[0, 1]) - (t[2, 0] - t[0, 0]) * y) / det
            c = ((t[1, 0] - t[0, 0]) * y - x * (t[1, 1] - t[0, 1])) / det
            shares = np.stack([1 - b - c, b, c], -1)
            inside = (shares >= -0.02).all(-1)
            out[y0:y1, x0:x1][inside] = (shares @ values[q[tri]])[inside]
    far, (iy, ix) = ndimage.distance_transform_edt(np.isnan(out[..., 0]), return_indices=True)
    return out[iy, ix], far > 6


lips = group["upper_lip"] | group["lower_lip"]
from_eye = np.array([0, *EYES[0]["middle"][1:]])
shown, empty = drawn_over(
    np.c_[
        (kept_shape[: len(keep)] - from_eye) * 1000,
        np.stack(
            [
                lips * 1.0,
                np.clip(1.15 - away(in_lids, 8) / 4, 0, 1),
                np.clip(1.5 - away(in_mouth, 8) / 2, 0, 1) * ~lips,
                group["ears"] * 1.0,
            ],
            1,
        )[keep],
    ]
)
shown[empty] = [0, 0, -9999, 0, 0, 0, 0]
# Millimetres from between the eyes: aside, back and up.
aside, back, up = np.abs(shown[..., 0]), shown[..., 1], shown[..., 2]
on_lips, on_lids, by_mouth, on_ears = (shown[..., k] for k in range(3, 7))
edge = lambda a, lo, hi: smooth_step((a - lo) / (hi - lo))
off_ears = 1 - np.clip(on_ears * 1.5, 0, 1)

line = np.interp(aside, [9, 14, 24, 36, 46, 56], [15.5, 17, 19.5, 21.5, 19.5, 13.5])
thick = np.interp(aside, [9, 14, 24, 36, 46, 56], [2.4, 4.2, 4.1, 3.2, 2.1, 0.8])
brows = 1 - edge(np.abs(up - line) / thick, 0.45, 1.25)
brows = brows * edge(aside, 8, 14) * (1 - edge(aside, 51, 58)) * (back < 60)

on_axis = (kept_shape[: len(keep)] - from_eye) * 1000
on_axis = on_axis[(np.abs(on_axis[:, 0]) < 5) & (np.abs(on_axis[:, 2] - 20) < 15)]
round_head = np.degrees(np.arctan2(aside, on_axis[:, 1].max() / 2 - back))
hairline = PchipInterpolator(
    [0, 22, 38, 50, 60, 70, 80, 95, 115, 140, 180],
    [66, 67, 62, 47, 26, -2, 2, 0, -30, -62, -68],
)(round_head)
scalp = edge(up - hairline, -5, 7) * off_ears

top_of_beard = np.interp(aside, [0, 12, 26, 40, 60, 75], [-47, -47, -54, -56, -38, -16])
beard = (1 - edge(up - top_of_beard, -5, 4)) * edge(up, -128, -108) * (1 - edge(back, 62, 84))
beard = beard * off_ears * (1 - np.clip(ndimage.gaussian_filter(on_lips, 1.5) * 1.6, 0, 1))

blush = np.exp(-(((aside - 42) / 18) ** 2 + ((up + 34) / 16) ** 2)) * (back < 60)
nose = np.exp(-((aside / 12) ** 2 + ((up + 36) / 11) ** 2)) * (back < 5)
blush = np.maximum.reduce([blush, 0.8 * nose, 0.6 * on_ears])


def nails():
    """MakeHuman's say which way the back of each finger is; the nail is drawn
    there, for the scans' points are a third of a nail apart."""
    mask = np.maximum(m_masks["nails"], 0)
    at = lambda x: np.clip((x * MASK).astype(int), 0, MASK - 1)
    nearest = m_uv[CORNERS[np.arange(len(known)), SHARES.argmax(1)]]
    nail = np.zeros(count)
    nail[known] = mask[at(1 - nearest[:, 1]), at(nearest[:, 0])]
    here = shown[..., :3] / 1000 + from_eye
    on_hand = (up < -400) & ~empty
    place, facing = regressor @ base, normals(base, quads)
    out = np.zeros((MASK, MASK))
    for side in SIDES.values():
        fingers = {}
        for f in ("thumb", "index", "middle", "ring", "pinky"):
            ends = [JOINT[f"{side}_hand_{f}_{k}"] for k in (3, 4)]
            own = body["skinning_weights"][ends].sum(0) > 0.5
            out_of_it = unit((facing[own] * nail[own][:, None]).sum(0))
            fingers[f] = (*place[ends], own, out_of_it)
        common = np.mean([x[3] for f, x in fingers.items() if f != "thumb"], 0)
        for f, (a, c, own, n) in fingers.items():
            along = unit(c - a)
            n = n if f == "thumb" else n + common
            n = unit(n - along * (n @ along))
            across, long = np.cross(along, n), np.linalg.norm(c - a)
            tip = ((base[own] - c) @ along).max()
            end = own & ((base - c) @ along > -0.6 * long)
            wide = 0.8 * np.quantile(np.abs((base[end] - c) @ across), 0.97)
            p = here - c
            down, sideways, above = tip - p @ along, p @ across / wide, p @ n
            close = on_hand & (np.abs(down) < 0.05) & (np.abs(sideways) < 1.4)
            close &= (above > -0.001) & (above < 0.02)
            half = 0.47 * long / 2
            shape = (np.abs((down - 0.0012 - half) / half) ** 3 + np.abs(sideways) ** 3) ** (1 / 3)
            out = np.maximum(out, np.where(close, 1 - edge(shape, 0.90, 1.06), 0))
    return out


masks = {
    "lips": ndimage.gaussian_filter(on_lips, 1.0),
    "eyelids": on_lids,
    "nails": ndimage.gaussian_filter(nails(), 0.5),
    "mouth": by_mouth,
    "blush": blush,
    "brows": brows,
    "scalp": scalp,
    "beard": beard,
}
put("masks", np.rint(np.clip(np.array(list(masks.values())), 0, 1) * 31).astype(np.uint8))

# --- writing -----------------------------------------------------------------

header = {
    "points": points,
    "extra": len(kept_mirror) - points,
    "faces": len(kept_quads),
    "components": COMPONENTS,
    "step": STEP,
    "detail_step": DETAIL_STEP,
    "keys": KEYS,
    "sliders": M["sliders"],
    "expressions": EXPRESSIONS,
    "bones": bones,
    "eyes": eyes,
    "upright": True,
    "masks": {"size": MASK, "names": list(masks)},
    "arrays": arrays,
}
header = json.dumps(header, separators=(",", ":")).encode()
packed = len(header).to_bytes(4, "little") + header + b"".join(chunks)
with open(OUT, "wb") as f:
    f.write(b"KHUMAN1\n" + len(packed).to_bytes(4, "little") + zlib.compress(packed, 9))
print("%.1f MB, %.1f as written" % (len(packed) / 1e6, os.path.getsize(OUT) / 1e6))
