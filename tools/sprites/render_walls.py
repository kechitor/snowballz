"""Runs inside Blender 2.79: renders the pieces of the snow walls (the cells
of data/walls.png, see src/wall.rs) from wall.blend: its snow block (the
Cube, with its snow material), lights (as suns), camera angle and ground; and the
ice of ICE.blend (loser.blend: the ice block).

    blender -b wall.blend --python render_walls.py -- ICE.blend OUT SCALE

Writes OUT/ROW-COL.png, each 64*SCALE square.  A cell holds one arm of a
wall tile, from the tile's middle (at 32, 40 in the cell) towards a
neighbour: columns E, SE, S, SW, W, NW, N, NE, then the same reaching back
a little past the middle (for corners).  Rows: snow one, two and three
thirds high, full height battered, ice, battered ice.

An arm is one solid block (wall.blend's Cube stretched along it, no
bevels or gaps), and its snow is laid out by the distance from the tile's
middle and mirrored for the opposite arm: where two arms meet - in a
tile's middle, or between two tiles - their snow is the same, so a
straight wall shows no joins; only its ends are shaded."""
import bpy, math, random, sys
from mathutils import Vector

args = sys.argv[sys.argv.index('--') + 1:]
ice_file, out, scale = args[0], args[1], int(args[2])
scene = bpy.context.scene
objects = bpy.data.objects

# sizes in the game's pixels; one tile (32 pixels) is as wide as the
# penguins' tile in their files
U = 8.82758617401123 / 32
TILT = math.cos(math.radians(45))  # the camera looks down at 45 degrees
THICK = 9
HIGH = 17          # 3 courses (12 pixels high on the screen)
ARMS = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]

snow = bpy.data.materials['snow']
# (the snow's speckles laid out along the wall: see uv() below)
for t in snow.texture_slots:
    if t:
        t.texture_coords = 'UV'
        t.diffuse_color_factor = 0.6
with bpy.data.libraries.load(ice_file) as (src, dst):
    dst.materials = ['ice']
ice = dst.materials[0]
for t in ice.texture_slots:
    if t and t.texture_coords in ('ORCO', 'GLOBAL', 'OBJECT'):
        t.texture_coords = 'UV'

# wall.blend's snow block: the shape every arm is made of
block_mesh = objects['Cube'].data
objects.remove(objects['Cube'], do_unlink=True)
# the ground (catching the shadows), where the lights were set up for
ground = objects['Plane.004']
BASE = Vector((0, 0, min((ground.matrix_world * Vector(c)).z for c in ground.bound_box)))
# wall.blend's lamps turned into suns, each from where it was and as
# bright as it was at the wall: a point lamp lights the two ends of an arm
# differently, so the arms of a straight wall didn't match where they met
OVERHEAD_DIM = 0.75
FRONT_LOW = 0.45
lamps = [o for o in objects if o.type == 'LAMP']
falloff = {o.name: (o.data.energy, o.data.distance, o.data.falloff_type) for o in lamps}
for o in lamps:
    energy, distance, kind = falloff[o.name]
    r = (o.location - BASE).length
    if kind == 'INVERSE_LINEAR':
        energy *= distance / (distance + r)
    # (the lamps share their settings: each gets its own)
    o.data = o.data.copy()
    o.data.type = 'SUN'
    # (the one right overhead, at full strength, washes the top out)
    d = (o.location - BASE).normalized()
    o.data.energy = energy * (OVERHEAD_DIM if d.z > 0.97 else 1.0)
    if d.y < -0.6 and o.data.shadow_method == 'NOSHADOW':
        # the ones in front, lower: onto the wall's front more than its top
        # (as near lamps they lit the front about as much as the top)
        o.location = BASE + Vector((d.x, d.y, d.z * FRONT_LOW)).normalized() * (o.location - BASE).length
    if o.data.shadow_method != 'NOSHADOW':
        # the one casting shadows shines straight from the front, so a
        # tile's shadow falls behind it and not on the tile next to it
        o.location.x = BASE.x
    # (the old file gave them a half turn in their delta rotation, which
    # only counts in quaternion mode)
    o.delta_rotation_quaternion = (1, 0, 0, 0)
    o.rotation_mode = 'QUATERNION'
    o.rotation_quaternion = (o.location - BASE).to_track_quat('Z', 'Y')

cam = scene.camera
cam.data.type = 'ORTHO'
cam.data.ortho_scale = 64 * U
cam.rotation_mode = 'XYZ'
cam.rotation_euler = (math.radians(45), 0, 0)
cam.location = BASE + Vector((0, -math.sin(math.radians(45)), math.cos(math.radians(45)))) * 40
# the tile's middle 8 pixels below the cell's middle
cam.data.shift_x = 0
cam.data.shift_y = 8 / 64

render = scene.render
render.resolution_x = render.resolution_y = 64 * scale
render.resolution_percentage = 100
render.alpha_mode = 'TRANSPARENT'
render.use_compositing = False
render.image_settings.file_format = 'PNG'
render.image_settings.color_mode = 'RGBA'

made = []
# the snow's pattern: this many game pixels to one unit of the texture
PATTERN = 24.0


def world(gx, gy):
    """A point on the ground, in the game's pixels, to Blender's units:
    seen at 45 degrees, the ground's depth looks shorter."""
    return Vector((gx * U, -gy * U / TILT, 0))


def block(col, d0, d1, z0, z1, material):
    """A solid block along arm `col` (its direction), from d0 to d1 game
    pixels from the tile's middle (negative: back past it), z0 to z1
    pixels high: wall.blend's Cube, stretched there."""
    dx, dy = ARMS[col % 8]
    n = math.hypot(dx, dy)
    along = world(dx / n, dy / n)          # one game pixel along the arm
    per = along.length / U                 # (game pixels per pixel of ground: 1, or more on a slant)
    axis = along.normalized()
    side = Vector((-axis.y, axis.x, 0))
    # the opposite arms (W, NW, N, NE) are mirror images of E, SE, S, SW:
    # their snow's "across" runs the same way on the ground
    flip = -1 if col % 8 >= 4 else 1
    me = block_mesh.copy()
    for v in me.vertices:
        a = d1 if v.co.x > 0 else d0
        c = (THICK / 2) * (1 if v.co.y > 0 else -1)
        z = z1 if v.co.z > 0 else z0
        v.co = BASE + axis * (a * per * U) + side * (c * U) + Vector((0, 0, z * U))
    # the snow laid out by the distance from the tile's middle
    if not me.uv_textures:
        me.uv_textures.new()
    uv = me.uv_layers.active.data
    for poly in me.polygons:
        nrm = poly.normal
        for li in poly.loop_indices:
            co = me.vertices[me.loops[li].vertex_index].co - BASE
            d = co.dot(axis) / (per * U)
            c = co.dot(side) / U * flip
            z = co.z / U
            if abs(nrm.z) > 0.5:
                u, w = d, c
            elif abs(nrm.dot(side)) > 0.5:
                u, w = d, z
            else:
                u, w = c, z
            uv[li].uv = (abs(u) / PATTERN, w / PATTERN)
    me.materials.clear()
    me.materials.append(material)
    o = objects.new('block', me)
    scene.objects.link(o)
    made.append(o)


def arm(col, row):
    dx, dy = ARMS[col % 8]
    reach = 16 * math.hypot(dx, dy)
    back = -THICK / 2 if col >= 8 else 0
    rnd = random.Random(col * 10 + row)
    material = ice if row >= 4 else snow
    if row in (3, 5):
        # battered: a piece knocked out of its top
        cut = rnd.uniform(0.35, 0.65)
        block(col, back, reach * cut, 0, HIGH, material)
        block(col, reach * cut, reach, 0, HIGH * rnd.uniform(0.45, 0.65), material)
        return
    high = {0: HIGH / 3, 1: HIGH * 2 / 3}.get(row, HIGH)
    block(col, back, reach, 0, high, material)


for row in range(6):
    for col in range(16):
        arm(col, row)
        render.filepath = '%s/%d-%d.png' % (out, row, col)
        bpy.ops.render.render(write_still=True)
        for o in made:
            me = o.data
            objects.remove(o, do_unlink=True)
            bpy.data.meshes.remove(me)
        made.clear()
