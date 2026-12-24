"""The parent passes data separately, never as Python source."""
import json
import os
import sys

import bpy

command, payload = sys.argv[sys.argv.index("--") + 1:]
params = json.loads(payload)
if "input" in params:
    bpy.ops.wm.open_mainfile(filepath=os.path.abspath(params["input"]), use_scripts=False)

scene = bpy.context.scene
if command == "object add":
    builders = {
        "cube": bpy.ops.mesh.primitive_cube_add,
        "sphere": bpy.ops.mesh.primitive_uv_sphere_add,
        "plane": bpy.ops.mesh.primitive_plane_add,
        "cylinder": bpy.ops.mesh.primitive_cylinder_add,
    }
    builders[params["shape"]](location=tuple(params.get(k, 0) for k in "xyz"))
    bpy.context.object.name = params["name"]
elif command == "material create":
    obj = bpy.data.objects[params["object"]]
    mat = bpy.data.materials.new(params["name"])
    color = tuple(params.get(k, 0.5) for k in "rgb") + (1.0,)
    mat.diffuse_color = color  # Viewport only. Renders read the shader.
    if mat.node_tree is None:
        mat.use_nodes = True
    for node in mat.node_tree.nodes:
        if node.type == "BSDF_PRINCIPLED":
            node.inputs["Base Color"].default_value = color
    obj.data.materials.clear()
    obj.data.materials.append(mat)
elif command == "render":
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = params.get("samples", 8)
    scene.render.resolution_x = params.get("width", 640)
    scene.render.resolution_y = params.get("height", 480)
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.use_file_extension = False
    scene.render.filepath = os.path.abspath(params["output"])
    bpy.ops.render.render(write_still=True)

if command not in ("scene inspect", "render"):
    bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(params["output"]), compress=False)

result = {
    "scene": scene.name,
    "objects": sorted(o.name for o in scene.objects),
    "materials": sorted(m.name for m in bpy.data.materials),
    "version": bpy.app.version_string,
}
print("CRAFT_RESULT " + json.dumps(result), flush=True)
