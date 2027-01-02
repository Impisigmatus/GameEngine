#!/usr/bin/env python3
"""Bake the original Night Shift cat rig with Blender's Python.

Run `blender -b --python export_cat_rig.py -- OUTPUT_DIRECTORY`.
The same script also runs with CPython and the bpy wheel. The argument is an
existing directory. Sprite tiles, the source scene and the final packed PNG
are written there. Packing uses ffmpeg from PATH.
"""

import math
import sys
import subprocess
import struct
from pathlib import Path


DIRECTIONS = 32
POSTURES = 18
TILE = 288
CAMERA_ANGLE = math.radians(35)
WORLD_WIDTH = 2.60


def material(name, colors, pattern=None, anchor=None):
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = (*colors[-1], 1)
    mat.use_nodes = True
    nodes = mat.node_tree.nodes
    links = mat.node_tree.links
    bsdf = nodes.get("Principled BSDF")
    bsdf.inputs["Roughness"].default_value = 0.78 if pattern else 0.64
    sheen = bsdf.inputs.get("Sheen Weight") or bsdf.inputs.get("Sheen")
    if sheen is not None:
        sheen.default_value = 0.18 if pattern else 0
    if not pattern:
        bsdf.inputs["Base Color"].default_value = (*colors[0], 1)
        return mat

    def assign(node, key, value):
        if isinstance(value, bpy.types.NodeSocket):
            links.new(value, node.inputs[key])
        else:
            node.inputs[key].default_value = value

    def math_node(op, a, b=0):
        node = nodes.new("ShaderNodeMath")
        node.operation = op
        assign(node, 0, a)
        assign(node, 1, b)
        return node.outputs[0]

    def ramp(value, low, high, color_a, color_b):
        node = nodes.new("ShaderNodeValToRGB")
        node.color_ramp.interpolation = 'EASE'
        for point, position, color in zip(node.color_ramp.elements, (low, high), (color_a, color_b)):
            point.position = position
            point.color = (*color, 1)
        assign(node, 0, value)
        return node.outputs[0]

    def mix(factor, a, b):
        node = nodes.new("ShaderNodeMixRGB")
        for i, value in enumerate((factor, a, b)):
            assign(node, i, value)
        return node.outputs[0]

    coords = nodes.new("ShaderNodeTexCoord")
    coords.object = anchor
    vector = coords.outputs["Object"]
    axes = nodes.new("ShaderNodeSeparateXYZ")
    assign(axes, 0, vector)
    x, y, z = (axes.outputs[k] for k in ("X", "Y", "Z"))
    noise = nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 15
    noise.inputs["Detail"].default_value = 3
    assign(noise, "Vector", vector)
    mottling = noise.outputs["Fac"]

    if pattern == "body":
        # Sweep shoulder and flank stripes over the barrel of the ribs.
        arc = math_node("MULTIPLY", math_node("ABSOLUTE", y), 13)
        rise = math_node("MULTIPLY", math_node("SUBTRACT", z, 0.48), 10)
        flank = math_node("ADD", math_node("MULTIPLY", x, 40), math_node("MULTIPLY", math_node("SINE", math_node("ADD", arc, rise)), 1.8))
        # Narrow chevrons above the eyes and on the cheeks.
        facial = math_node("ADD", math_node("MULTIPLY", x, 110),
                           math_node("MULTIPLY", math_node("ABSOLUTE", y), 49))
        face_mask = ramp(math_node("MULTIPLY", math_node("SUBTRACT", x, 0.41), 7),
                         0.03, 0.64, (0, 0, 0), (1, 1, 1))
        band = mix(face_mask, flank, facial)
    else:
        band = math_node("MULTIPLY", z if pattern == "limb" else x, 34)
    ridges = math_node("SINE", math_node("ADD", band, math_node("MULTIPLY", mottling, 5.2)))
    marking = mottling if pattern == "fine" else math_node("MULTIPLY", math_node("ADD", ridges, 1), 0.5)
    coat = ramp(marking,
                0.06, 0.76, colors[0], colors[1])
    if pattern == "body":
        dorsal = ramp(math_node("MULTIPLY", math_node("ABSOLUTE", y), 10),
                      0.10, 0.61, (1, 1, 1), (0, 0, 0))
        upper = ramp(z, 0.57, 0.68, (0, 0, 0), (1, 1, 1))
        coat = mix(math_node("MULTIPLY", math_node("MULTIPLY", dorsal, upper), 0.74), coat, (*colors[0], 1))
        front = ramp(x, 0.33, 0.49, (0, 0, 0), (1, 1, 1))
        below = ramp(z, 0.49, 0.71, (1, 1, 1), (0, 0, 0))
        chest = math_node("MULTIPLY", front, below)
        coat = mix(chest, coat, (0.50, 0.42, 0.32, 1))
    strand_coords = nodes.new("ShaderNodeVectorMath")
    strand_coords.operation = 'MULTIPLY'
    assign(strand_coords, 0, vector)
    assign(strand_coords, 1, (110, 150, 40) if pattern == "limb" else (42, 135, 120))
    strands = nodes.new("ShaderNodeTexNoise")
    strands.inputs["Scale"].default_value = 1.0
    strands.inputs["Detail"].default_value = 2.0
    assign(strands, "Vector", strand_coords.outputs["Vector"])
    fibers = strands.outputs["Fac"]
    fur_tone = mix(fibers, (0.035, 0.026, 0.021, 1), (0.46, 0.37, 0.28, 1))
    assign(bsdf, "Base Color", mix(0.19, coat, fur_tone))
    bump = nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.29
    bump.inputs["Distance"].default_value = 0.009
    assign(bump, "Height", fibers)
    assign(bsdf, "Normal", bump.outputs["Normal"])
    return mat


def smooth(obj, mat, parent):
    obj.data.materials.append(mat)
    obj.parent = parent
    for polygon in obj.data.polygons:
        polygon.use_smooth = True
    return obj


def ellipsoid(name, loc, scale, mat, parent):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=24, ring_count=16, location=loc)
    obj = bpy.context.object
    obj.name = name
    # In object-space shaders the coordinates should be in scene units.
    obj.scale = scale
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
    return smooth(obj, mat, parent)


def leg_segment(name, width, material, parent):
    obj = ellipsoid(name, (0, 0, 0), (width, width * 0.86, 0.5), material, parent)
    return obj


def ear(name, side, fur, inner, parent):
    profile = [
        (0.50, side * 0.057, 0.788), (0.56, side * 0.163, 0.786),
        (0.49, side * 0.137, 0.955), (0.42, side * 0.066, 0.820),
        (0.42, side * 0.142, 0.808),
    ]
    mesh = bpy.data.meshes.new(name)
    pivot = Vector((0.50, side * 0.10, 0.80))
    mesh.from_pydata([Vector(p) - pivot for p in profile], [], [(0, 1, 2), (0, 2, 3), (3, 2, 4), (4, 2, 1), (0, 3, 4, 1)])
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    smooth(obj, fur, parent)
    obj.data.materials.append(inner)
    obj.data.polygons[0].material_index = 1
    bevel = obj.modifiers.new("Rounded ear", 'BEVEL')
    bevel.width = 0.012
    bevel.segments = 3
    obj.location = pivot
    return obj


def create_cat():
    root = bpy.data.objects.new("Cat heading", None)
    bpy.context.collection.objects.link(root)
    body = bpy.data.objects.new("Cat spine", None)
    bpy.context.collection.objects.link(body)
    body.parent = root
    palette = ((0.035, 0.027, 0.022), (0.171, 0.133, 0.099))
    fur = material("Grey brown tabby", palette, "body", body)
    leg_fur = material("Leg bands", palette, "limb")
    tail_fur = material("Tail rings", palette, "tail", body)
    cream = material("Ivory muzzle and toes", ((0.65, 0.57, 0.44), (0.78, 0.70, 0.59)), "fine")
    inner = material("Inner ear", ((0.31, 0.19, 0.16),))
    teal = material("Worn slate teal collar", ((0.040, 0.095, 0.085),))
    eye = material("Olive amber iris", ((0.47, 0.38, 0.13),))
    dark = material("Pupils and nose", ((0.034, 0.023, 0.021),))
    glint = material("Catchlight", ((0.92, 0.88, 0.76),))


    hull = [
        ellipsoid("Ribs", (0.02, 0, 0.48), (0.46, 0.177, 0.195), fur, body),
        ellipsoid("Hips", (-0.29, 0, 0.48), (0.235, 0.165, 0.182), fur, body),
        ellipsoid("Shoulders", (0.24, 0, 0.50), (0.235, 0.159, 0.198), fur, body),
        ellipsoid("Neck", (0.39, 0, 0.60), (0.142, 0.120, 0.18), fur, body),
        ellipsoid("Head", (0.52, 0, 0.733), (0.157, 0.130, 0.128), fur, body),
    ]
    bpy.ops.object.select_all(action='DESELECT')
    for obj in hull:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = hull[0]
    bpy.ops.object.join()
    torso = bpy.context.object
    torso.name = "Continuous body, neck and head"
    torso.data.remesh_voxel_size = 0.012
    bpy.ops.object.voxel_remesh()
    modifier = torso.modifiers.new("Smooth anatomical contours", 'SMOOTH')
    modifier.factor = 1.15
    modifier.iterations = 7
    for polygon in torso.data.polygons:
        polygon.use_smooth = True

    ears = []
    for side in (-1, 1):
        ears.append(ear("Ear", side, fur, inner, body))
        ellipsoid("Muzzle", (0.635, side * 0.044, 0.687), (0.078, 0.057, 0.050), cream, body)
        ellipsoid("Iris", (0.602, side * 0.108, 0.752), (0.042, 0.017, 0.030), eye, body)
        ellipsoid("Pupil", (0.613, side * 0.120, 0.753), (0.012, 0.010, 0.025), dark, body)
        ellipsoid("Eye glint", (0.621, side * 0.127, 0.764), (0.005, 0.005, 0.005), glint, body)
    ellipsoid("Nose", (0.702, 0, 0.706), (0.021, 0.034, 0.018), dark, body)
    bpy.ops.mesh.primitive_torus_add(major_radius=0.125, minor_radius=0.014,
                                     major_segments=36, minor_segments=10,
                                     location=(0.40, 0, 0.63),
                                     rotation=(0, math.radians(60), 0))
    smooth(bpy.context.object, teal, body).name = "Collar"

    legs = []
    for front in (True, False):
        for side in (-1, 1):
            hip = Vector((0.27 if front else -0.29, side * 0.123, 0.445))
            upper = leg_segment("Shoulder or thigh", 0.070 if front else 0.085, leg_fur, root)
            lower = leg_segment("Forearm or hock", 0.040 if front else 0.046, leg_fur, root)
            toe = ellipsoid("Paw", (0, 0, 0), (0.073, 0.049, 0.036), cream, root)
            legs.append((hip, front, side, upper, lower, toe))

    tail = bpy.data.curves.new("Tail", 'CURVE')
    tail.dimensions = '3D'
    tail.bevel_depth = 0.055
    tail.bevel_resolution = 4
    spine = tail.splines.new('BEZIER')
    spine.bezier_points.add(4)
    for i, point in enumerate(spine.bezier_points):
        point.handle_left_type = point.handle_right_type = 'AUTO'
        point.radius = 1 - i * 0.195
    obj = bpy.data.objects.new("Tail", tail)
    bpy.context.collection.objects.link(obj)
    obj.parent = body
    obj.data.materials.append(tail_fur)
    return root, body, legs, spine, ears


def pose_body(cat, heading, sit, sneak, stretch=0):
    root, body, legs, tail, ears = cat
    root.rotation_euler.z = heading
    body.location.z = -0.13 * sit - 0.22 * sneak
    body.rotation_euler = (0, -0.30 * sit + 0.04 * sneak, 0)
    body.scale = (1.0 + stretch, 1.0, 1.0 - 0.35 * stretch)
    for side, obj in zip((-1, 1), ears):
        obj.rotation_euler = (-side * 0.36 * sneak, -0.95 * sneak, 0)

    for _, _, _, upper, lower, toe in legs:
        upper.hide_render = lower.hide_render = toe.hide_render = True
    standing = [(-0.49, 0, 0.52), (-0.68, 0.02, 0.49), (-0.87, 0.07, 0.42),
                (-1.04, 0.13, 0.39), (-1.15, 0.19, 0.43)]
    seated = [(-0.46, 0, 0.46), (-0.55, 0.10, 0.27), (-0.53, 0.25, 0.25),
              (-0.31, 0.27, 0.25), (-0.14, 0.18, 0.26)]
    for point, rest, curled in zip(tail.bezier_points, standing, seated):
        point.co = Vector(rest).lerp(Vector(curled), sit)


def pack(out, pattern, columns, rows, name):
    subprocess.run(
        ["ffmpeg", "-v", "error", "-y", "-threads", "1",
         "-i", str(out / pattern), "-frames:v", "1",
         "-vf", f"tile={columns}x{rows}:color=black@0", str(out / name)],
        check=True,
    )


def pack_imported_limbs(out, name="cat-rig-legs.png", *, discard_black=False):
    """Discard detached fibers from the transparent cut planes."""
    atlas = bytearray(TILE * TILE * 5 * 4)
    for index in range(5):
        path = out / f"part-{index:03}.png"
        pixels = subprocess.check_output(
            ["ffmpeg", "-v", "error", "-threads", "1", "-i", str(path),
             "-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo", "-"]
        )
        if len(pixels) != TILE * TILE * 4:
            raise ValueError(f"{path}: invalid tile")
        pending = {
            (i % TILE, i // TILE) for i, value in enumerate(pixels[3::4])
            if value and (not discard_black or any(pixels[i*4:i*4+3]))
        }
        largest = []
        while pending:
            connected = [pending.pop()]
            for x, y in connected:
                for iy in range(y - 1, y + 2):
                    for ix in range(x - 1, x + 2):
                        if (ix, iy) in pending:
                            pending.remove((ix, iy))
                            connected.append((ix, iy))
            if len(connected) > len(largest):
                largest = connected
        if not largest or any(min(x, y, TILE - 1 - x, TILE - 1 - y) < 2 for x, y in largest):
            raise ValueError(f"{path}: limb silhouette is empty or clipped")
        for x, y in largest:
            src = (y * TILE + x) * 4
            dst = (y * TILE * 5 + index * TILE + x) * 4
            atlas[dst:dst+4] = pixels[src:src+4]
    subprocess.run(
        ["ffmpeg", "-v", "error", "-y", "-threads", "1", "-f", "rawvideo",
         "-pix_fmt", "rgba", "-s", f"{TILE*5}x{TILE}", "-i", "-",
         "-frames:v", "1", str(out / name)],
        input=atlas, check=True,
    )


def pack_body(out, frame_count=DIRECTIONS * POSTURES, stem="cat-rig-body"):
    """Preserve each tile's original origin while removing empty texels."""
    frames = []
    with subprocess.Popen(
        ["ffmpeg", "-v", "error", "-threads", "1", "-i", str(out / "body-%03d.png"),
         "-pix_fmt", "rgba", "-f", "rawvideo", "-"],
        stdout=subprocess.PIPE,
    ) as decoder:
        for index in range(frame_count):
            pixels = decoder.stdout.read(TILE * TILE * 4)
            if len(pixels) != TILE * TILE * 4:
                raise ValueError(f"Missing body tile {index}")
            alpha = pixels[3::4]
            rows = [(y, [x for x, opacity in enumerate(alpha[y*TILE:(y+1)*TILE]) if opacity > 0])
                    for y in range(TILE)]
            occupied = [(y, xs[0], xs[-1]) for y, xs in rows if xs]
            first = min(left for _, left, _ in occupied)
            last = max(right for _, _, right in occupied)
            x, y = first - 2, occupied[0][0] - 2
            right, bottom = last + 3, occupied[-1][0] + 3
            if min(x, y) < 0 or max(right, bottom) > TILE:
                raise ValueError(f"Body tile {index} touches the canvas edge")
            width, height = right - x, bottom - y
            pieces = [pixels[(row*TILE+x)*4:(row*TILE+right)*4] for row in range(y, bottom)]
            frames.append((index, x, y, width, height, pieces))
        if decoder.wait():
            raise ValueError("Body tile decoding failed")

    width_limit = 4096
    x = y = shelf_height = 0
    placements = [None] * len(frames)
    for index, sx, sy, width, height, _ in sorted(frames, key=lambda item: -item[4]):
        if x + width > width_limit:
            y += shelf_height
            x = shelf_height = 0
        placements[index] = (x, y, width, height, sx, sy)
        x += width
        shelf_height = max(shelf_height, height)
    height_limit = y + shelf_height
    if height_limit > 4096:
        raise ValueError(f"Packed atlas is too tall: {height_limit}")
    atlas = bytearray(width_limit * height_limit * 4)
    for rect, frame in zip(placements, frames):
        x, y, width, _, _, _ = rect
        for row, pixels in enumerate(frame[-1]):
            offset = ((y + row) * width_limit + x) * 4
            atlas[offset:offset + width * 4] = pixels
    subprocess.run(
        ["ffmpeg", "-v", "error", "-y", "-threads", "1", "-f", "rawvideo",
         "-pix_fmt", "rgba", "-s", f"{width_limit}x{height_limit}", "-i", "-",
         "-frames:v", "1", str(out / f"{stem}.png")],
        input=atlas, check=True,
    )
    (out / f"{stem}.bin").write_bytes(
        b"".join(struct.pack("<6H", *rect) for rect in placements)
    )


def render_parts(scene, cat, out):
    root, _, legs, _, _ = cat
    candidates = [legs[0][3], legs[0][4], legs[2][3], legs[2][4], legs[0][5]]
    root.rotation_euler.z = 0
    for obj in bpy.context.scene.objects:
        if obj.type in {'MESH', 'CURVE'}:
            obj.hide_render = True
    camera = scene.camera
    for index, obj in enumerate(candidates):
        obj.hide_render = False
        obj.location = (0, 0, 0)
        obj.rotation_euler = (0, 0, 0)
        obj.scale = (1, 1, 1)
        if index < 4:
            camera.location = (0, -5, 0)
            camera.data.ortho_scale = 1.15
        else:
            camera.location = (0, 0, 5)
            camera.data.ortho_scale = 0.26
        camera.rotation_euler = (-camera.location).to_track_quat('-Z', 'Y').to_euler()
        scene.render.filepath = str(out / f"part-{index:03}.png")
        bpy.ops.render.render(write_still=True)
        obj.hide_render = True
    pack(out, "part-%03d.png", 5, 1, "cat-rig-legs.png")


def configure():
    scene = bpy.context.scene
    scene.render.engine = 'CYCLES'
    scene.cycles.device = 'CPU'
    scene.cycles.samples = 24
    scene.cycles.use_denoising = False
    scene.render.threads_mode = 'FIXED'
    scene.render.threads = 2
    scene.render.resolution_x = scene.render.resolution_y = TILE
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = True
    scene.render.image_settings.file_format = 'PNG'
    scene.render.image_settings.color_mode = 'RGBA'
    scene.world = bpy.data.worlds.new("Studio world")
    scene.world.color = (0.40, 0.40, 0.40)
    camera_data = bpy.data.cameras.new("Sprite camera")
    camera = bpy.data.objects.new("Sprite camera", camera_data)
    scene.collection.objects.link(camera)
    camera.location = (0, -8 * math.cos(CAMERA_ANGLE), 0.24 + 8 * math.sin(CAMERA_ANGLE))
    camera.rotation_euler = (Vector((0, 0, 0.24)) - camera.location).to_track_quat('-Z', 'Y').to_euler()
    camera_data.type = 'ORTHO'
    camera_data.ortho_scale = WORLD_WIDTH
    scene.camera = camera
    for name, pos, power, size in [
        ("Key", (-3, -4, 5), 260, 4.0),
        ("Fill", (4, -2, 4), 150, 5.0),
        ("Rim", (-1, 4, 5), 220, 4.0),
    ]:
        data = bpy.data.lights.new(name, 'AREA')
        data.energy, data.shape, data.size = power, 'DISK', size
        obj = bpy.data.objects.new(name, data)
        scene.collection.objects.link(obj)
        obj.location = pos
        obj.rotation_euler = (-obj.location).to_track_quat('-Z', 'Y').to_euler()
    return scene


def main():
    args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
    out = Path(args[0]).resolve()
    preview = len(args) > 1 and args[1] == "--preview"
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = configure()
    cat = create_cat()
    pose_body(cat, 0, 0, 0)
    if not preview:
        bpy.ops.wm.save_as_mainfile(filepath=str(out / "cat-rig.blend"))
    for d in range(0, DIRECTIONS, 4) if preview else range(DIRECTIONS):
        angle = math.tau * d / DIRECTIONS
        heading = math.atan2(math.sin(angle) / math.sin(CAMERA_ANGLE), math.cos(angle))
        for key in (0, 6, 12, 17) if preview else range(POSTURES):
            sit = max(0, 6 - key) / 6
            sneak = max(0, key - 6) / 6 if key <= 12 else 0
            stretch = (key - 15) * 0.028 if key > 12 else 0
            pose_body(cat, heading, sit, sneak, stretch)
            index = d * POSTURES + key
            scene.render.filepath = str(out / f"body-{index:03}.png")
            bpy.ops.render.render(write_still=True)
    if not preview:
        pack_body(out)
        render_parts(scene, cat, out)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--pack":
        directory = Path(sys.argv[2]).resolve()
        pack_body(directory)
        pack_imported_limbs(directory)
    else:
        import bpy
        from mathutils import Vector

        main()
