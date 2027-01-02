"""Render the Night Shift source model in Blender 5.3 without modifying it.

Open the .blend with --disable-autoexec and pass OUTPUT_DIRECTORY after --.
Pass --preview for eight body directions, or --parts-only to re-render the limbs.
Pack the frames with export_cat_rig.py --pack OUTPUT_DIRECTORY.
"""
import math
import sys
import traceback
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

TILE = 288
DIRECTIONS = 32
POSTURES = 18
SPAN = 9.2
ELEVATION = math.radians(35)


def camera(scene, angle, elevation, span, target):
    normal = Vector((math.cos(angle)*math.cos(elevation),
                     math.sin(angle)*math.cos(elevation), math.sin(elevation)))
    view = scene.camera
    view.location = Vector(target) + normal * 14
    view.rotation_euler = (-normal).to_track_quat('-Z', 'Y').to_euler()
    view.data.type = 'ORTHO'
    view.data.ortho_scale = span


def clip_materials(collection, root):
    """Give each source group its own world height window; alpha softens overlaps."""
    windows = {}
    for obj in collection.objects:
        if obj.type == 'CURVES':
            obj.visible_shadow = False
        for slot in obj.material_slots:
            original = slot.material
            if original is None:
                continue
            if original.name not in windows:
                mat = original.copy()
                mat.use_nodes = True
                nodes, links = mat.node_tree.nodes, mat.node_tree.links
                output = next(n for n in nodes if n.type == 'OUTPUT_MATERIAL' and n.is_active_output)
                surface = output.inputs['Surface']
                source = surface.links[0].from_socket
                # The cut follows the shoulder when the torso lowers.
                position = nodes.new('ShaderNodeTexCoord')
                position.object = root
                xyz = nodes.new('ShaderNodeSeparateXYZ')
                links.new(position.outputs['Object'], xyz.inputs[0])
                lower = nodes.new('ShaderNodeMapRange')
                upper = nodes.new('ShaderNodeMapRange')
                for node in (lower, upper):
                    node.clamp = True
                    links.new(xyz.outputs['Z'], node.inputs['Value'])
                upper.inputs['To Min'].default_value = 1
                upper.inputs['To Max'].default_value = 0
                opacity = nodes.new('ShaderNodeMath')
                opacity.operation = 'MULTIPLY'
                links.new(lower.outputs[0], opacity.inputs[0])
                links.new(upper.outputs[0], opacity.inputs[1])
                transparent = nodes.new('ShaderNodeBsdfTransparent')
                mix = nodes.new('ShaderNodeMixShader')
                links.new(opacity.outputs[0], mix.inputs[0])
                links.new(transparent.outputs[0], mix.inputs[1])
                links.new(source, mix.inputs[2])
                links.new(mix.outputs[0], surface)
                windows[original.name] = (mat, lower, upper, xyz)
            slot.material = windows[original.name][0]
    return windows


def clip(windows, low, high, fade=0.075):
    for _, lower, upper, _ in windows.values():
        lower.inputs['From Min'].default_value = low - fade
        lower.inputs['From Max'].default_value = low + fade
        upper.inputs['From Min'].default_value = high - fade
        upper.inputs['From Max'].default_value = high + fade


def render(scene, path):
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)


def main(out, preview, resume, parts_only, log):
    scene = bpy.context.scene
    cat = next(c for c in scene.collection.children if c.name.startswith('CAT'))
    groups = sorted(cat.children, key=lambda group: group.name)
    if len(groups) != 6:
        raise ValueError("Expected torso, four feet and tail in CAT")
    scene.render.resolution_x = scene.render.resolution_y = TILE
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = 'PNG'
    scene.render.image_settings.color_mode = 'RGBA'
    scene.render.film_transparent = True
    scene.render.threads_mode = 'FIXED'
    scene.render.threads = 2
    scene.render.use_persistent_data = False
    scene.cycles.samples = 12 if preview else 20
    scene.cycles.adaptive_threshold = 0.045
    scene.cycles.use_denoising = True
    scene.cycles.transparent_max_bounces = 16
    preferences = bpy.context.preferences.addons['cycles'].preferences
    try:
        preferences.compute_device_type = 'OPTIX'
        preferences.refresh_devices()
        for device in preferences.devices:
            device.use = device.type == 'OPTIX'
        scene.cycles.device = 'GPU' if any(d.use for d in preferences.devices) else 'CPU'
    except (TypeError, RuntimeError):
        scene.cycles.device = 'CPU'
    print(scene.cycles.device, file=log, flush=True)

    roots = [next(o for o in group.objects if o.type == 'MESH') for group in groups]
    matrices = [o.matrix_world.copy() for o in roots]
    ears = [(o, o.matrix_world.copy()) for o in groups[0].objects
            if o.name.startswith('Ушная раковина')]
    windows = [clip_materials(group, root)
               for group, root in zip(groups[1:5], roots[1:5])]
    for i, window in enumerate(windows):
        clip(window, 1.53 if i < 2 else 1.58, 4)

    directions = range(0, DIRECTIONS, 4) if preview else range(DIRECTIONS)
    for direction in () if parts_only else directions:
        angle = math.tau * direction / DIRECTIONS
        azimuth = -math.pi / 2 - math.atan2(math.sin(angle) / math.sin(ELEVATION), math.cos(angle))
        camera(scene, azimuth, ELEVATION, SPAN, (0, 0, SPAN*5/32/math.cos(ELEVATION)))
        for key in (0, 6, 12, 17) if preview else range(POSTURES):
            sit = max(0, 6-key)/6
            sneak = (key-6)/6 if 6 < key <= 12 else 0
            stretch = (key-15)*0.020 if key > 12 else 0
            transform = (Matrix.Translation((0, 0, -0.46*sit-0.64*sneak))
                         @ Matrix.Rotation(-0.25*sit+0.035*sneak, 4, 'Y')
                         @ Matrix.Diagonal((1+stretch, 1, 1, 1)))
            for root, initial in zip(roots, matrices):
                root.matrix_world = transform @ initial
            for ear, initial in ears:
                side = -1 if ear.name.endswith('-1') else 1
                hinge = Vector((1.90, side*0.35, 3.21))
                fold = (Matrix.Translation(hinge)
                        @ Matrix.Rotation(-0.74*sneak, 4, 'Y')
                        @ Matrix.Translation(-hinge))
                ear.matrix_world = transform @ fold @ initial
            pivot = Vector((-1.7, 0, 2.25))
            curl = Matrix.Translation(pivot) @ Matrix.Rotation(0.90*sit, 4, 'Z') @ Matrix.Translation(-pivot)
            roots[5].matrix_world = transform @ curl @ matrices[5]
            index = direction * POSTURES + key
            path = out / f'body-{index:03}.png'
            if not resume or not path.is_file():
                render(scene, path)
            print('body', index, file=log, flush=True)

    for group, root, matrix in zip(groups, roots, matrices):
        group.hide_render = True
        root.matrix_world = matrix

    for window in windows:
        for material, _, _, xyz in window.values():
            # Limb tiles are rendered in the neutral scene. In this case
            # cut the actual displaced curves by their rendered height.
            geometry = material.node_tree.nodes.new('ShaderNodeNewGeometry')
            material.node_tree.links.new(geometry.outputs['Position'], xyz.inputs[0])

    # Keep fur overlap at joints. The Rust anchors account for this framing.
    for index, (leg, cx, cy, cz, span, low, high) in enumerate((
        (1, 1.26, -.43, 1.49, 1.55, .91, 2.21),
        (1, 1.33, -.38, .78, 1.48, .34, 1.20),
        (3, -1.42, -.36, 1.68, 2.10, .79, 2.68),
        (3, -1.60, -.36, .69, 1.54, .30, 1.00),
        (1, 1.45, -.36, .14, .96, -.15, .26),
    )):
        groups[leg+1].hide_render = False
        clip(windows[leg], low, high, fade=0.14)
        camera(scene, -math.pi/2, math.radians(28) if index == 4 else 0, span, (cx, cy, cz))
        render(scene, out / f'part-{index:03}.png')
        groups[leg+1].hide_render = True
        print('part', index, file=log, flush=True)


if __name__ == '__main__':
    args = sys.argv[sys.argv.index('--')+1:]
    out = Path(args[0])
    out.mkdir(parents=True, exist_ok=True)
    with (out / 'status.log').open('w', encoding='utf-8') as log:
        try:
            main(out, '--preview' in args, '--resume' in args, '--parts-only' in args, log)
            print('SUCCESS', file=log, flush=True)
        except Exception:
            traceback.print_exc(file=log)
            raise
