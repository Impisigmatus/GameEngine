"""Bake the supplied Night Shift dog model, without saving changes to the blend."""

import math
import sys
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

sys.path.insert(0, str(Path(__file__).resolve().parent))
from render_imported_cat import camera, clip, clip_materials, render

TILE = 288
DIRECTIONS = 32
SPAN = 9.2
ELEVATION = math.radians(35)
# Height and pitch are in model units and are shared with the runtime profile.
POSES = ((0.0, 0.0, 1.0), (0.03, -0.04, 1.0), (-0.04, 0.03, 1.025),
         (-0.10, 0.06, 0.98), (-0.30, 0.10, 0.96))
# Collection, crop center, canvas width, transparent height bounds.
PARTS = (
    (2, (1.40, -0.42, 2.01), 2.20, 1.43, 2.62),
    (2, (1.42, -0.38, 0.87), 2.35, 0.36, 1.77),
    (4, (-1.52, -0.38, 1.62), 3.10, 0.65, 2.60),
    (4, (-1.88, -0.36, 0.47), 1.65, 0.36, 0.91),
    (2, (1.53, -0.37, 0.12), 1.42, -0.12, 0.30),
)


def configure(scene):
    scene.render.resolution_x = scene.render.resolution_y = TILE
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.film_transparent = True
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 2
    scene.render.use_persistent_data = False
    scene.cycles.samples = 12


def main(output, preview, resume, parts_only):
    scene = bpy.context.scene
    dog = next(group for group in scene.collection.children if group.name.startswith("DOG"))
    groups = sorted(dog.children, key=lambda group: group.name)
    if len(groups) != 6 or not scene.camera:
        raise ValueError("Expected the six DOG collections and an orthographic camera")
    output.mkdir(parents=True, exist_ok=True)
    configure(scene)
    roots = [next(obj for obj in group.objects if obj.type == "MESH") for group in groups]
    worlds = [(obj, obj.matrix_world.copy()) for group in groups
              for obj in group.objects if obj.parent not in group.objects[:]]
    windows = {i: clip_materials(groups[i], roots[i]) for i in range(1, 5)}
    for index, window in windows.items():
        clip(window, 2.32 if index < 3 else 2.30, 5.0, fade=0.16)

    # Side-on faces +X on the screen. The azimuth correction compensates
    # for the camera's vertical foreshortening at diagonal headings.
    directions = () if parts_only else range(0, DIRECTIONS, 4 if preview else 1)
    for direction in directions:
        angle = math.tau * direction / DIRECTIONS
        azimuth = -math.pi / 2 - math.atan2(math.sin(angle) / math.sin(ELEVATION),
                                            math.cos(angle))
        camera(scene, azimuth, ELEVATION, SPAN, (0, 0, SPAN * 5 / 32 / math.cos(ELEVATION)))
        for key in (0,) if preview else range(len(POSES)):
            height, pitch, stretch = POSES[key]
            transform = (Matrix.Translation((0, 0, height))
                         @ Matrix.Rotation(pitch, 4, "Y")
                         @ Matrix.Diagonal((stretch, 1, 1, 1)))
            for obj, original in worlds:
                obj.matrix_world = transform @ original
            path = output / f"body-{direction * len(POSES) + key:03}.png"
            if not resume or not path.is_file():
                render(scene, path)

    for obj, original in worlds:
        obj.matrix_world = original
    for group in groups:
        group.hide_render = True
    for window in windows.values():
        for material, _, _, xyz in window.values():
            geometry = material.node_tree.nodes.new("ShaderNodeNewGeometry")
            material.node_tree.links.new(geometry.outputs["Position"], xyz.inputs[0])
    for index, (group, center, span, low, high) in enumerate(PARTS):
        groups[group].hide_render = False
        clip(windows[group], low, high, fade=0.11)
        camera(scene, -math.pi / 2, math.radians(28) if index == 4 else 0, span, Vector(center))
        path = output / f"part-{index:03}.png"
        if not resume or not path.is_file():
            render(scene, path)
        groups[group].hide_render = True


if __name__ == "__main__":
    arguments = sys.argv[sys.argv.index("--") + 1:]
    main(Path(arguments[0]), "--preview" in arguments, "--resume" in arguments,
         "--parts-only" in arguments)
