"""Where the builders of a school and a training camp stand: as close to
the half-built hall as a penguin gets without any of it (its body, the cap
on top) overlapping the picture.  Run after rendering data/schoolbuild.png
and data/trainingcampbuild.png (make_sprites.py), and paste the arrays it
prints into src/hall.rs (`EDGE_SCHOOL`, `EDGE_CAMP`).

    python3 tools/sprites/measure_halls.py [--show OUT.png]

Old pixels (the game's 128 x 128 picture); the hall's foot is BASE in
hall.rs.  The hall is its picture's convex hull filled in (alpha over ALPHA:
the soft shadow doesn't count), so a gap in a half-built wall lets nobody in.
Each value is how far from BASE a builder's feet are when it comes from that
way (direction i is i * 360 / N degrees, 0 pointing right, 90 down; y grows
downwards): coming in from far off, the last place where the penguin's box
(BOX: left, right, top, bottom of its body round its feet) is still clear of
the hall, less nothing, plus CLEAR.  --show draws the hall, its hull and
where builders on the tiles round it stand (feet and box), as build_spot
puts them.  Only Pillow is needed."""
import math, os, sys
from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.path.join(HERE, '..', '..', 'data')
BASE = (64.0, 80.0)
N = 64
ALPHA = 153
# a gathering penguin round its feet (gathercrystal.png and its cap,
# measured: about 16 wide and 21 high above its feet)
BOX = (-8.0, 8.0, -21.0, 0.0)
CLEAR = 1.5
STEP = 0.25


def hull(points):
    """Monotone chain convex hull."""
    pts = sorted(set(points))
    if len(pts) < 3:
        return pts

    def cross(o, a, b):
        return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])

    lower, upper = [], []
    for p in pts:
        while len(lower) >= 2 and cross(lower[-2], lower[-1], p) <= 0:
            lower.pop()
        lower.append(p)
    for p in reversed(pts):
        while len(upper) >= 2 and cross(upper[-2], upper[-1], p) <= 0:
            upper.pop()
        upper.append(p)
    return lower[:-1] + upper[:-1]


# (the filled hull is drawn this many pixels a game pixel, with room round
# the picture for penguins outside it)
K = 4
PAD = 64


def hall_mask(name):
    im = Image.open(os.path.join(DATA, name + '.png')).convert('RGBA')
    k = im.width / 128.0
    a = im.split()[3].load()
    pts = [(x / k, y / k) for y in range(0, im.height, 2) for x in range(0, im.width, 2) if a[x, y] > ALPHA]
    poly = hull(pts)
    mask = Image.new('L', ((128 + 2 * PAD) * K, (128 + 2 * PAD) * K), 0)
    ImageDraw.Draw(mask).polygon([((x + PAD) * K, (y + PAD) * K) for x, y in poly], fill=255)
    return im, poly, mask


def clear(mask, feet):
    """Is a penguin with its feet here clear of the hall?"""
    l, r, t, b = BOX
    box = [int((feet[0] + l + PAD) * K), int((feet[1] + t + PAD) * K), int(math.ceil((feet[0] + r + PAD) * K)), int(math.ceil((feet[1] + b + PAD) * K))]
    return mask.crop(box).getbbox() is None


def profile(mask):
    out = []
    for i in range(N):
        t = math.radians(i * 360.0 / N)
        d = (math.cos(t), math.sin(t))
        r = 120.0
        while r > 0 and clear(mask, (BASE[0] + d[0] * (r - STEP), BASE[1] + d[1] * (r - STEP))):
            r -= STEP
        out.append(round(r + CLEAR, 1))
    return out


def edge_at(p, ang):
    """The distance at angle `ang` (radians), between the measured ones."""
    f = (math.degrees(ang) % 360.0) / (360.0 / N)
    i = int(f) % N
    return p[i] + (p[(i + 1) % N] - p[i]) * (f - int(f))


def builder_feet(p, tile):
    """Where build_spot puts the feet of a builder on `tile` (tiles from the
    hall's top left), in the picture."""
    vx, vy = tile[0] * 32 + 16 - BASE[0], tile[1] * 32 + 24 - BASE[1]
    n = math.hypot(vx, vy) or 1.0
    dx, dy = vx / n, vy / n
    r = edge_at(p, math.atan2(dy, dx))
    return BASE[0] + dx * r, BASE[1] + dy * r


def main():
    show = sys.argv[sys.argv.index('--show') + 1] if '--show' in sys.argv else None
    pics = []
    for name, const in [('schoolbuild', 'EDGE_SCHOOL'), ('trainingcampbuild', 'EDGE_CAMP')]:
        im, poly, mask = hall_mask(name)
        p = profile(mask)
        print('const %s: [f64; %d] = [%s];' % (const, N, ', '.join('%.1f' % v for v in p)))
        if show:
            pad = 48
            k = im.width / 128.0
            img = Image.new('RGBA', (int((128 + 2 * pad) * k), int((128 + 2 * pad) * k)), (90, 110, 140, 255))
            img.alpha_composite(im, (int(pad * k), int(pad * k)))
            d = ImageDraw.Draw(img)
            sx = lambda v: (v + pad) * k
            d.line([(sx(x), sx(y)) for x, y in poly] + [(sx(poly[0][0]), sx(poly[0][1]))], fill=(255, 60, 60, 255), width=3)
            ring = [(x, 4) for x in range(-1, 5)] + [(x, y) for y in range(0, 4) for x in (-1, 4)] + [(x, 0) for x in range(0, 4)]
            for t in ring:
                fx, fy = builder_feet(p, t)
                l, r, top, b = BOX
                d.rectangle([sx(fx + l), sx(fy + top), sx(fx + r), sx(fy + b)], outline=(255, 230, 0, 255), width=2)
                d.ellipse([sx(fx) - 6, sx(fy) - 6, sx(fx) + 6, sx(fy) + 6], fill=(255, 230, 0, 255))
            pics.append(img)
    if show:
        sheet = Image.new('RGBA', (sum(p.width for p in pics), max(p.height for p in pics)))
        x = 0
        for p in pics:
            sheet.paste(p, (x, 0))
            x += p.width
        sheet.save(show)


if __name__ == '__main__':
    main()
