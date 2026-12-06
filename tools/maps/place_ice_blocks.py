"""Put 1x1 ice blocks (ResKind::Ice, ICE_COLOR in resources.png) into the
game's own maps: as many as the map has fishing holes, one near each hole.

    python3 tools/maps/place_ice_blocks.py

Each block goes 2..6 tiles from its fishing hole, about as far from the
nearest igloo as the hole is (so the map stays as fair as its fish), on a
free tile with nothing round it (no resource, igloo, power-up or other
block next to it, so no path gets shut). Ice blocks already in a map are
removed first, so running it again gives the same maps.  Needs Pillow."""
import io, math, os, zipfile
from PIL import Image

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..')
MAPS = ['crystalcrises', 'iceland', 'smallcrystalrush', 'whiteforest']
FISH = (0, 255, 255, 255)
ICE_BLOCK = (128, 192, 255, 255)   # world::ICE_COLOR
MOUND = 3                          # world::SNOW_SIZE (snow mounds: white pixel, top left)
SNOW = (255, 255, 255, 255)
IGLOO = 4                          # world::IGLOO_SIZE
LAND_ICE = (0, 255, 255, 255)
NEAR, FAR = 2, 6


def read_ini(z):
    igloos, powerups, section = [], [], ''
    for line in z.read('settings.ini').decode().splitlines():
        line = line.strip()
        if line.startswith('['):
            section = line.strip('[]').lower()
            continue
        sep = '=' if '=' in line else ':'
        if sep not in line or line.startswith(';'):
            continue
        v = line.split(sep, 1)[1].strip()
        if section == 'igloos':
            igloos.append(tuple(int(p) for p in v.split(',')))
        elif section == 'powerups':
            p = v.split(',')
            powerups.append((int(p[1]), int(p[2])))
    return igloos, powerups


def place(name):
    path = os.path.join(ROOT, 'maps', name + '.zip')
    with zipfile.ZipFile(path) as z:
        entries = [(i, z.read(i.filename)) for i in z.infolist()]
        igloos, powerups = read_ini(z)
        res = Image.open(io.BytesIO(z.read('resources.png'))).convert('RGBA')
        land = Image.open(io.BytesIO(z.read('land.png'))).convert('RGBA') if 'land.png' in z.namelist() else None
    w, h = res.size
    for y in range(h):
        for x in range(w):
            if res.getpixel((x, y)) == ICE_BLOCK:
                res.putpixel((x, y), (0, 0, 0, 0))

    blocked = set()
    for ix, iy in igloos:
        blocked.update((ix + a, iy + b) for a in range(IGLOO) for b in range(IGLOO))
    for y in range(h):
        for x in range(w):
            c = res.getpixel((x, y))
            if c == SNOW:
                blocked.update((x + a, y + b) for a in range(MOUND) for b in range(MOUND))
            elif c[3]:
                blocked.add((x, y))
    blocked.update(powerups)
    centres = [(ix + IGLOO / 2, iy + IGLOO / 2) for ix, iy in igloos]

    def home_dist(p):
        return min(math.dist(p, c) for c in centres)

    def ok(x, y):
        if not (1 <= x < w - 1 and 1 <= y < h - 1):
            return False
        return all((x + a, y + b) not in blocked for a in (-1, 0, 1) for b in (-1, 0, 1))

    fish = [(x, y) for y in range(h) for x in range(w) if res.getpixel((x, y)) == FISH]
    placed = []
    for fx, fy in fish:
        want = home_dist((fx, fy))
        best = None
        for y in range(fy - FAR, fy + FAR + 1):
            for x in range(fx - FAR, fx + FAR + 1):
                d = math.dist((x, y), (fx, fy))
                if not (NEAR <= d <= FAR) or not ok(x, y):
                    continue
                score = abs(home_dist((x, y)) - want) * 2 + d
                if land is not None and land.getpixel((x, y)) == LAND_ICE:
                    score -= 1   # (on the frozen lake, like the fish, if it can)
                if best is None or score < best[0]:
                    best = (score, (x, y))
        if best is None:
            raise SystemExit('%s: no room for an ice block near the fish at %s' % (name, (fx, fy)))
        x, y = best[1]
        placed.append((x, y))
        blocked.add((x, y))
        res.putpixel((x, y), ICE_BLOCK)

    out = io.BytesIO()
    res.save(out, 'PNG')
    tmp = path + '.new'
    with zipfile.ZipFile(tmp, 'w') as z:
        for info, data in entries:
            if info.filename == 'resources.png':
                data = out.getvalue()
            z.writestr(info, data, compress_type=info.compress_type)
    os.replace(tmp, path)
    print('%s: %d fishing holes, %d ice blocks: %s' % (name, len(fish), len(placed), placed))


def main():
    for name in MAPS:
        place(name)


if __name__ == '__main__':
    main()
