"""Runs inside Blender 2.79: measures tower.blend's deck (the yellow planks
round the top) and the pillars standing on it, and renders a map of where
each pillar shows in the tower's picture (make_sprites.py cuts them out of
it), so the game can draw a pillar in front of a penguin behind it.

    blender -b tower.blend --python render_tower_parts.py -- OUT SCALE

Writes OUT/pillar-ids.png (the tower picture's size times SCALE): pillar n
in red (n + 1) * 30, the rest black; and prints

    DECK cx cy rx ry           the deck's ellipse in the picture (old pixels)
    PILLAR n u v ru rv         pillar n's foot on the deck: (u, v) in the deck's
                               ellipse (-1..1; v: -1 back, 1 front), and its
                               half size there (ru, rv)

(the numbers go into src/tower.rs: DECK and PILLARS)."""
import bpy, bmesh, sys
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Vector

out, scale = sys.argv[-2], float(sys.argv[-1])
scene = bpy.context.scene
render = scene.render
cam = scene.camera
W = render.resolution_x * render.resolution_percentage / 100
H = render.resolution_y * render.resolution_percentage / 100


def first_material(o):
    ms = [m for m in o.data.materials if m] if o.type == 'MESH' else []
    return ms[0].name if ms else None


def world_verts(o):
    return [o.matrix_world * v.co for v in o.data.vertices]


def pic(co):
    """A point in the world to the picture's old pixels."""
    p = world_to_camera_view(scene, cam, co)
    return (p.x * W, (1 - p.y) * H)


# the deck
deck = [v for o in scene.objects if first_material(o) == 'wood.001' for v in world_verts(o)]
lo = Vector((min(v.x for v in deck), min(v.y for v in deck), 0))
hi = Vector((max(v.x for v in deck), max(v.y for v in deck), 0))
top = max(v.z for v in deck)
centre = Vector(((lo.x + hi.x) / 2, (lo.y + hi.y) / 2, top))
radius = max(hi.x - lo.x, hi.y - lo.y) / 2
c = pic(centre)
rx = pic(centre + Vector((radius, 0, 0)))[0] - c[0]
ry = pic(centre - Vector((0, radius, 0)))[1] - c[1]
print('DECK %.1f %.1f %.1f %.1f' % (c[0], c[1], rx, ry))

# the pillars: the parts of the one mesh standing on the deck, split up
posts = [o for o in scene.objects if first_material(o) == 'Material.001' and 5.6 < min(v.z for v in world_verts(o)) < 6.5]
pillars = []
for o in posts:
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.verts.ensure_lookup_table()
    seen = set()
    for v in bm.verts:
        if v.index in seen:
            continue
        part, todo = [], [v]
        seen.add(v.index)
        while todo:
            a = todo.pop()
            part.append(a.index)
            for e in a.link_edges:
                b = e.other_vert(a)
                if b.index not in seen:
                    seen.add(b.index)
                    todo.append(b)
        pillars.append((o, part))
    bm.free()

# (one object per pillar)
made = []
for o, part in pillars:
    me = o.data.copy()
    bm = bmesh.new()
    bm.from_mesh(me)
    bm.verts.ensure_lookup_table()
    keep = set(part)
    bmesh.ops.delete(bm, geom=[v for v in bm.verts if v.index not in keep], context=1)
    bm.to_mesh(me)
    bm.free()
    p = bpy.data.objects.new('pillar', me)
    p.matrix_world = o.matrix_world
    scene.objects.link(p)
    made.append(p)
for o in posts:
    o.hide_render = True
scene.update()

# an ID map: every pillar in a colour of its own, the rest black (all
# flat), so the parts of each pillar that show in the tower's picture can
# be cut out of it
def flat(c):
    m = bpy.data.materials.new('id')
    m.diffuse_color = c
    m.use_shadeless = True
    return m


black = flat((0, 0, 0))
done = set()
for o in scene.objects:
    if o.type != 'MESH' or o in made:
        continue
    if first_material(o) == 'Material':
        o.hide_render = True  # the ground
    if o.data.name not in done:
        done.add(o.data.name)
        o.data.materials.clear()
        o.data.materials.append(black)
render.resolution_x, render.resolution_y, render.resolution_percentage = round(W * scale), round(H * scale), 100
render.alpha_mode = 'TRANSPARENT'
render.use_antialiasing = False
render.use_compositing = False
render.image_settings.file_format = 'PNG'
render.image_settings.color_mode = 'RGBA'
for n, p in enumerate(made):
    p.data.materials.clear()
    p.data.materials.append(flat(((n + 1) * 30 / 255, 0, 0)))
    vs = world_verts(p)
    zmin = min(v.z for v in vs)
    foot = [v for v in vs if v.z < zmin + 0.05]
    f = Vector((sum(v.x for v in foot) / len(foot), sum(v.y for v in foot) / len(foot), top))
    half = max(max(v.x for v in vs) - min(v.x for v in vs), max(v.y for v in vs) - min(v.y for v in vs)) / 2
    u = (f.x - centre.x) / radius
    v = -(f.y - centre.y) / radius
    print('PILLAR %d %.3f %.3f %.3f %.3f' % (n, u, v, half / radius, half / radius))
render.filepath = '%s/pillar-ids.png' % out
bpy.ops.render.render(write_still=True)
