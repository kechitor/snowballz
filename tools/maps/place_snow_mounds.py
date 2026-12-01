"""Put snow mounds into the game's maps (a white pixel at each mound's top
left tile in resources.png), where the automatic placement (one per pair of
neighbouring igloos, see World::snow_pairs) isn't what the map wants.

    python3 tools/maps/place_snow_mounds.py

Each layout below is a list of mounds; a mound is
  ('between', (x, y), (x, y))  halfway between two igloos (their top left
                               tiles, as in settings.ini), as equally far
                               from both as the ground allows
  ('point', (x, y))            as near that tile as it fits, as equally far
                               from every igloo as it can
  ('ring',)                    one between every two igloos next to each
                               other round the map's middle
Mounds already in a map are removed first, so running it again gives the
same maps.  Needs Pillow."""
import io, math, os, zipfile
from PIL import Image

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..')
SNOW = (255, 255, 255, 255)
ICE = (0, 255, 255, 255)
SIZE = 3          # world::SNOW_SIZE
IGLOO = 4         # world::IGLOO_SIZE
DOOR_AWAY = 5     # a mound's middle at least this far from any igloo door

LAYOUTS = {
    # one in the middle of the map, for all three
    'iceland': [('point', (50, 50))],
    # one between each two neighbours round the lake
    'crystalcrises': [('ring',)],
    # the pairs the game picks, and one more for the top right two
    'whiteforest': [
        ('between', (18, 16), (76, 23)),
        ('between', (100, 130), (122, 87)),
        ('between', (32, 140), (53, 107)),
        ('between', (15, 95), (44, 60)),
        ('between', (76, 23), (140, 40)),
    ],
}


def read_map(z):
    ini = z.read('settings.ini').decode()
    igloos, powerups, section = [], [], ''
    for line in ini.splitlines():
        line = line.strip()
        if line.startswith('['):
            section = line.strip('[]').lower()
            continue
        sep = '=' if '=' in line else ':'
        if sep not in line:
            continue
        v = line.split(sep, 1)[1].strip()
        if section == 'igloos':
            x, y = (int(p) for p in v.split(','))
            igloos.append((x, y))
        elif section == 'powerups':
            p = v.split(',')
            powerups.append((int(p[1]), int(p[2])))
    res = Image.open(io.BytesIO(z.read('resources.png'))).convert('RGBA')
    land = Image.open(io.BytesIO(z.read('land.png'))).convert('RGBA') if 'land.png' in z.namelist() else None
    return igloos, powerups, res, land


def place(name):
    path = os.path.join(ROOT, 'maps', name + '.zip')
    with zipfile.ZipFile(path) as z:
        entries = [(i, z.read(i.filename)) for i in z.infolist()]
        igloos, powerups, res, land = read_map(z)
    w, h = res.size
    # (old mounds out)
    for y in range(h):
        for x in range(w):
            if res.getpixel((x, y)) == SNOW:
                res.putpixel((x, y), (0, 0, 0, 0))
    taken = set()   # tiles of the mounds placed so far
    igloo_tiles = {(ix + a, iy + b) for ix, iy in igloos for a in range(IGLOO) for b in range(IGLOO)}

    def inside(x, y):
        return 0 <= x < w and 0 <= y < h

    def free(x, y):
        return inside(x, y) and (x, y) not in igloo_tiles and (x, y) not in taken and res.getpixel((x, y))[3] == 0

    def fits(x, y):
        for yy in range(y, y + SIZE):
            for xx in range(x, x + SIZE):
                if not free(xx, yy) or (land and land.getpixel((xx, yy)) == ICE):
                    return False
        # (clear round it, off power-ups and igloo doors)
        for yy in range(y - 1, y + SIZE + 1):
            for xx in range(x - 1, x + SIZE + 1):
                if not free(xx, yy) or (xx, yy) in powerups:
                    return False
        c = (x + SIZE // 2, y + SIZE // 2)
        return all(max(abs(ix - c[0]), abs(iy - c[1])) >= DOOR_AWAY for ix, iy in igloos)

    def spot(target, doors, weight, reach):
        best = None
        tx, ty = round(target[0]), round(target[1])
        for y in range(ty - reach, ty + reach + 1):
            for x in range(tx - reach, tx + reach + 1):
                c = (x + SIZE // 2, y + SIZE // 2)
                d = [math.dist(c, p) for p in doors]
                score = (max(d) - min(d)) * weight + math.dist(c, target)
                if (best is None or score < best[0]) and fits(x, y):
                    best = (score, (x, y))
        if best is None:
            raise SystemExit('%s: no room for a mound near %s' % (name, target))
        return best[1]

    mounds = []

    def add(s):
        mounds.append(s)
        taken.update((s[0] + a, s[1] + b) for a in range(SIZE) for b in range(SIZE))

    for m in LAYOUTS[name]:
        if m[0] == 'ring':
            cx = sum(x for x, _ in igloos) / len(igloos)
            cy = sum(y for _, y in igloos) / len(igloos)
            ring = sorted(igloos, key=lambda p: math.atan2(p[1] - cy, p[0] - cx))
            pairs = [(ring[i], ring[(i + 1) % len(ring)]) for i in range(len(ring))]
        elif m[0] == 'between':
            pairs = [(m[1], m[2])]
        else:
            pairs = []
            add(spot(m[1], igloos, 1.0, 25))
        for a, b in pairs:
            assert a in igloos and b in igloos, (name, a, b)
            mid = ((a[0] + b[0]) / 2, (a[1] + b[1]) / 2)
            add(spot(mid, [a, b], 3.0, max(12, int(math.dist(a, b) / 2))))
    for x, y in mounds:
        res.putpixel((x, y), SNOW)
    out = io.BytesIO()
    res.save(out, 'PNG')
    tmp = path + '.new'
    with zipfile.ZipFile(tmp, 'w') as z:
        for info, data in entries:
            if info.filename == 'resources.png':
                data = out.getvalue()
            z.writestr(info, data, compress_type=info.compress_type)
    os.replace(tmp, path)
    print(name, 'mounds (top left tiles):', mounds)


def main():
    for name in LAYOUTS:
        place(name)


if __name__ == '__main__':
    main()
