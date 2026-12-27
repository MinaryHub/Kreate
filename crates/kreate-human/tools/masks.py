# Run by build_data.py, with its names: the masks the skin is painted by.
#
# Lips, eyelids, nails, the inside of the mouth and the ears are MPFB's own
# masks. Brows, scalp, beard and cheeks are drawn here, where they are on a
# plain grown face, in millimetres from between its eyes: a texel is asked
# where on the face it is.

from scipy import ndimage
from scipy.interpolate import PchipInterpolator

MASK = 1024
plain = np.zeros(len(macro))
for i, k in enumerate(keys):
    # Grown, of average build, halfway between the sexes and the ancestries.
    if k[0] == 0 and k[3] == 2:
        plain[i] = 1 / 6
    if k[0] == 1 and k[2:] == [2, 1, 1]:
        plain[i] = 1 / 2
face_shape = base_shape + np.tensordot(plain, macro, 1)
eye_mid = np.mean([face_shape[len(kept) + e["front"]] for e in eyes], axis=0)
mm = (face_shape[: len(kept)] - eye_mid) * 1000

where = np.full((MASK, MASK, 3), np.nan)
for n in body_faces:
    if part[n] == 1:
        continue
    for tri in ((0, 1, 2), (0, 2, 3)):
        t = uvs[corner_uv[n][list(tri)]] * [MASK, -MASK] + [0, MASK]
        p = mm[quads[n][list(tri)]]
        x0, y0 = np.maximum(0, np.floor(t.min(0) - 1)).astype(int)
        x1, y1 = np.minimum(MASK, np.ceil(t.max(0) + 1)).astype(int)
        gx, gy = np.meshgrid(np.arange(x0, x1) + 0.5, np.arange(y0, y1) + 0.5)
        d = (t[1, 0] - t[0, 0]) * (t[2, 1] - t[0, 1]) - (t[2, 0] - t[0, 0]) * (t[1, 1] - t[0, 1])
        if abs(d) < 1e-9:
            continue
        b1 = ((gx - t[0, 0]) * (t[2, 1] - t[0, 1]) - (t[2, 0] - t[0, 0]) * (gy - t[0, 1])) / d
        b2 = ((t[1, 0] - t[0, 0]) * (gy - t[0, 1]) - (gx - t[0, 0]) * (t[1, 1] - t[0, 1])) / d
        b0 = 1 - b1 - b2
        inside = (b0 >= -0.02) & (b1 >= -0.02) & (b2 >= -0.02)
        spot = b0[..., None] * p[0] + b1[..., None] * p[1] + b2[..., None] * p[2]
        where[y0:y1, x0:x1][inside] = spot[inside]
empty = np.isnan(where[..., 0])
far, (iy, ix) = ndimage.distance_transform_edt(empty, return_indices=True)
where = where[iy, ix]
where[far > 6] = [0, 0, -9999]
X, Y, Z = np.abs(where[..., 0]), where[..., 1], where[..., 2]


def edge(a, lo, hi):
    """0 at `lo`, 1 at `hi`, smoothly."""
    t = np.clip((a - lo) / (hi - lo), 0, 1)
    return t * t * (3 - 2 * t)


# Brows: an arch over each eye, thick at its inner end and thin at its tail.
line = np.interp(X, [9, 14, 24, 36, 46, 55], [14.0, 15.0, 17.5, 20.0, 18.5, 14.0])
thick = np.interp(X, [9, 14, 24, 36, 46, 55], [2.0, 4.0, 3.9, 3.0, 2.0, 0.8])
brows = (1 - edge(np.abs(Z - line) / thick, 0.45, 1.25)) * edge(X, 7, 13) * (1 - edge(X, 50, 57)) * (Y < 60)

# The scalp, from the hairline up: how high that is, all the way round from
# the forehead (0) by the ear (about 90) to the nape (180).
back_of_head = mm[(np.abs(mm[:, 0]) < 5) & (np.abs(mm[:, 2] - 20) < 15), 1].max()
middle = back_of_head / 2
turn = np.degrees(np.arctan2(X, -(Y - middle)))
hairline = PchipInterpolator(
    [0, 22, 38, 50, 60, 70, 80, 95, 115, 140, 180],
    [60, 61, 56, 42, 22, -6, 2, -2, -28, -52, -58],
)(turn)
scalp = edge(Z - hairline, -5, 7)
ears = mask_picture("ears", MASK)
scalp *= 1 - np.clip(ears * 1.5, 0, 1)

# Where a beard grows.
lips = mask_picture("lips", MASK)
upper = np.interp(X, [0, 12, 26, 40, 60, 75], [-40, -40, -47, -50, -34, -14])
beard = (1 - edge(Z - upper, -5, 4)) * edge(Z, -122, -104) * (1 - edge(Y, 62, 84))
beard *= 1 - np.clip(ears * 1.5, 0, 1)
beard *= 1 - np.clip(ndimage.gaussian_filter(lips, 1.5) * 1.6, 0, 1)

blush = np.exp(-(((X - 40) / 17) ** 2 + ((Z + 30) / 15) ** 2)) * (Y < 60)
blush = np.maximum(blush, 0.8 * np.exp(-((X / 11) ** 2 + ((Z + 32) / 10) ** 2)) * (Y < 5))
blush = np.maximum(blush, 0.6 * ears)
nails = np.maximum(mask_picture("fingernails", MASK), mask_picture("toenails", MASK))
MASKS = ["lips", "eyelids", "nails", "mouth", "blush", "brows", "scalp", "beard"]
drawn = [lips, mask_picture("eyelids", MASK), nails, mask_picture("inside-mouth", MASK), blush, brows, scalp, beard]
stack = np.array([np.rint(np.clip(m, 0, 1) * 31).astype(np.uint8) for m in drawn])
put("masks", stack)
