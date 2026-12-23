"""Build the 2.5D character atlas from approved chroma-key pose sheets.

Run from rug_rust: python scripts/hagga_photo.py WALK.png WORK.png TURN.png LIFT.png
Uses numpy, Pillow and OpenCV. Pose landmarks use the sheets' original pixels.
"""
import json
import sys
from pathlib import Path

import cv2
import numpy as np
from PIL import Image

CELL = (340, 352)
ORIGIN = np.array([122., 326.])
HEIGHT = 320.
OUT = Path("assets/witch")
GRID = np.stack(np.meshgrid(np.arange(CELL[0]), np.arange(CELL[1])), axis=-1).astype(np.float32)
cv2.setNumThreads(2)


def matte(path):
    rgb = np.asarray(Image.open(path).convert("RGB"), dtype=np.float32)
    red, green, blue = rgb.transpose(2, 0, 1)
    spill = green - np.maximum(red, blue)
    alpha = 1 - np.clip((spill - 24) / 100, 0, 1)
    rgba = np.dstack([red, green - np.maximum(0, spill) * (1 - alpha), blue, alpha * 255])
    # Filter and warp premultiplied color so edge filtering cannot add a green fringe.
    rgba[:, :, :3] *= alpha[:, :, None]
    return rgba.astype(np.float32)


def pose(sheet, index, columns, root_x, baseline, head_y, *, eye=None, mouth=None,
         grip=None, toe=None, detach=False, preserve_raised_shoe=False):
    height, width = sheet.shape[:2]
    col, row = index % columns, index // columns
    x0, x1 = round(col * width / columns), round((col + 1) * width / columns)
    y0, y1 = round(row * height / 2), round((row + 1) * height / 2)
    src = sheet[y0:y1, x0:x1].copy()
    if detach:
        # Everything past the lower knuckles in these poses is the exposed
        # broom. Keep the grip and sleeve pixels for the hand occlusion.
        gx, gy = grip
        yy, xx = np.ogrid[y0:y1, x0:x1]
        cut = gx - 9
        if preserve_raised_shoe:
            # Preserve the raised toe below the hand while removing the
            # complete photographed brush and its exposed shadow.
            toe_x, toe_y = toe
            cut = np.where((yy >= toe_y - 36) & (yy <= toe_y + 33), toe_x + 10, cut)
        src[(yy > gy + 10) & (xx > cut)] = 0.
    k = HEIGHT / (baseline - head_y)
    offset = ORIGIN - np.array([root_x - x0, baseline - y0]) * k
    image = cv2.warpAffine(src, np.column_stack([np.eye(2) * k, offset]), CELL,
                           flags=cv2.INTER_LINEAR)
    marks = {}
    for name, point in (("eye", eye), ("mouth", mouth), ("grip", grip), ("toe", toe)):
        if point is not None:
            marks[name] = (np.array(point, dtype=np.float32) - [root_x, baseline]) * k + ORIGIN
    return image, marks


def motion_between(start, end, count, silhouette=.45):
    first, before = start
    last, after = end
    feature = lambda pixels: cv2.cvtColor(np.clip(pixels[:, :, :3] + (255 - pixels[:, :, 3:]) * .25,
                                                0, 255).astype(np.uint8), cv2.COLOR_RGB2GRAY)
    flow = cv2.DISOpticalFlow_create(cv2.DISOPTICAL_FLOW_PRESET_MEDIUM)
    flow.setFinestScale(0)
    first_gray, last_gray = feature(first), feature(last)
    forward = flow.calc(first_gray, last_gray, None).clip(-82, 82)
    reverse = flow.calc(last_gray, first_gray, None).clip(-82, 82)
    for i in range(count):
        t = i / count
        if i == 0:
            yield start
            continue
        a = warp(first, forward, t)
        b = warp(last, reverse, 1. - t)
        mixed = a * (1. - t) + b * t
        # Silhouette favors the dominant pose where disocclusion has no
        # valid correspondence. Opaque cloth still mixes continuously.
        alpha_a, alpha_b = a[:, :, 3], b[:, :, 3]
        confidence = np.abs(alpha_a - alpha_b) / 255.
        dominant = a if t < .5 else b
        mask = (confidence * silhouette)[:, :, None]
        mixed = mixed * (1. - mask) + dominant * mask
        marks = {name: before[name] * (1 - t) + after[name] * t
                 for name in before.keys() & after.keys()}
        yield mixed, marks


def warp(image, field, weight):
    # Two inverse-warp refinements make translation and ankle arcs follow
    # the displaced features instead of simply fading two photographs.
    coords = GRID - weight * field
    for _ in range(2):
        coords = GRID - weight * cv2.remap(field, coords, None, cv2.INTER_LINEAR)
    return cv2.remap(image, coords, None, cv2.INTER_LINEAR)


def sequence(keys, count, loop=False):
    frames = []
    for first, last in zip(keys, keys[1:] + ([keys[0]] if loop else [])):
        frames.extend(motion_between(first, last, count))
    if not loop:
        frames.append(keys[-1])
    return frames


def upright_under(pose, dx=54., dy=25.):
    """Retract the arms and upper body in the return swing; hold the foot fixed."""
    pixels, markers = pose
    amount = np.clip((283. - GRID[:, :, 1]) / 240., 0., 1.) ** .8
    coords = GRID + np.stack([dx * amount, dy * amount], -1)
    image = cv2.remap(pixels, coords, None, cv2.INTER_LINEAR)
    transformed = {}
    for key, point in markers.items():
        p = point.copy()
        for _ in range(5):
            w = max(0., min(1., (283. - p[1]) / 240.)) ** .8
            p = point - np.array([dx, dy]) * w
        transformed[key] = p
    return image, transformed


def straight_rgba(pixels):
    rgba = pixels.copy()
    alpha = rgba[:, :, 3:4]
    rgba[:, :, :3] *= 255. / np.maximum(alpha, 1)
    return Image.fromarray(np.clip(rgba + .5, 0, 255).astype(np.uint8), "RGBA")


def make_atlas(groups):
    # All cells share a floor and waist registration. Lossless WebP preserves
    # the fine cloth and alpha edges when the sprite is scaled down.
    columns = 6
    entries = [(group, frame) for group, frames in groups.items() for frame in frames]
    atlas = Image.new("RGBA", (CELL[0] * columns, CELL[1] * ((len(entries) + columns - 1) // columns)))
    metadata = {name: [] for name in groups}
    for index, (group, (pixels, marks)) in enumerate(entries):
        x, y = (index % columns) * CELL[0], (index // columns) * CELL[1]
        atlas.paste(straight_rgba(pixels), (x, y))
        meta = {name: {"x": round(float(p[0]), 6), "y": round(float(p[1]), 6)}
                for name, point in marks.items() for p in [(point - ORIGIN) / HEIGHT]}
        metadata[group].append({"rect": [x, y, *CELL], **meta})
    atlas.save(OUT / "hagga-photo.webp", lossless=True, method=4)
    (OUT / "hagga-photo.json").write_text(json.dumps(metadata, separators=(",", ":")) + "\n")


def main():
    walk, work, turn, lift = [matte(path) for path in sys.argv[1:]]
    stand = []
    # Coordinates from the six and eight pose photography sheets. Pelvis
    # and floor registrations keep height and weight consistent.
    for i, (root, floor, head, eye, mouth) in enumerate([
        (218, 437, 17, (218, 57), (219, 76)), (645, 437, 15, (684, 53), (683, 72)),
        (1092, 437, 15, (1126, 51), (1130, 74)), (1534, 437, 15, None, None),
        (217, 879, 455, None, None), (675, 879, 455, None, None),
        (1111, 879, 455, (1090, 487), (1084, 506)), (1575, 879, 455, (1543, 487), (1540, 507)),
    ]):
        stand.append(pose(turn, i, 4, root, floor, head, eye=eye, mouth=mouth))
    walk_pose = []
    for i, (root, floor, head, eye, mouth) in enumerate([
        (218, 487, 12, (279, 49), (277, 72)), (732, 490, 12, (785, 49), (781, 72)),
        (1231, 490, 12, (1293, 49), (1290, 72)), (219, 1000, 525, (280, 562), (277, 585)),
        (731, 1001, 525, (784, 562), (781, 585)), (1238, 1001, 526, (1295, 562), (1292, 585)),
    ]):
        walk_pose.append(pose(walk, i, 3, root, floor, head, eye=eye, mouth=mouth))
    sweep_mid = pose(work, 1, 3, 694, 499, 16, grip=(790, 293), detach=True)
    sweep_end = pose(work, 2, 3, 1194, 499, 23, grip=(1356, 304), detach=True)
    sweep_start = upright_under(sweep_mid)
    # Shared registration keeps the back shoe still from the weight shift
    # onward. Head height reference is fixed so the forward bend is retained.
    lift_keys = [
        pose(lift, 0, 4, 219, 436, 13),
        pose(lift, 1, 4, 614, 437, 13),
        pose(lift, 2, 4, 1056, 437, 13),
        pose(lift, 3, 4, 1498, 437, 13, toe=(1643, 403)),
        pose(lift, 4, 4, 193, 879, 455, toe=(327, 841)),
        pose(lift, 5, 4, 625, 879, 455, toe=(769, 825)),
        pose(lift, 6, 4, 1062, 879, 455, toe=(1215, 821)),
    ]
    edge_step = list(motion_between(lift_keys[0], lift_keys[1], 24, silhouette=.84))
    edge_step.append(lift_keys[1])

    # Frames 28 and 50 mark rug contact and the end of upward travel
    # (0.46 and 0.84 seconds on the controller's one-second lift timeline).
    lift_frames = []
    for first, last, count in zip(lift_keys[1:], lift_keys[2:], [10, 10, 8, 11, 11]):
        lift_frames.extend(motion_between(first, last, count, silhouette=.86))
    lift_frames.extend([lift_keys[-1]] * 11)
    under_end = pose(lift, 7, 4, 1496, 879, 455, grip=(1595, 674),
                     toe=(1625, 823), detach=True, preserve_raised_shoe=True)
    under_start = upright_under(under_end, dx=33., dy=16.)
    make_atlas({
        "stand": stand,
        "turn": sequence(stand, 4, loop=True),
        "walk": sequence(walk_pose, 8, loop=True),
        "sweep": sequence([sweep_start, sweep_mid, sweep_end], 14),
        "edge_step": edge_step,
        "lift": lift_frames,
        "under": sequence([under_start, under_end], 22),
    })

    # Isolate the real broom from the exact side profile pose sheet, then
    # straighten its shaft for runtime orientation around the lower grip.
    u, v = np.meshgrid(np.linspace(-48, 48, 97), np.linspace(0, 1, 300))
    source_x = 1156. + 26. * v + u
    source_y = 182. + 254. * v
    brush = cv2.remap(turn, np.stack([source_x, source_y], -1).astype(np.float32), None, cv2.INTER_LINEAR)
    width = np.clip((v - .62) / .36, 0, 1) * 31 + 5.
    brush *= np.clip(width - np.abs(u) + 1.4, 0, 1)[:, :, None]
    straight_rgba(brush).save(OUT / "hagga-brush.png")


if __name__ == "__main__":
    main()
