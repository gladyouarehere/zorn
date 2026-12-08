# OBJ model parser

`parse_model(in data: Bytes, inout mesh: ModelMesh) -> ModelProblem` parses bytes without file access. Its mesh contains `vertices`, `normals` and fan-triangulated `triangles`. Triangle vertex indices are zero-based; normal indices are one-based, with zero meaning no normal. A successful result has `code == ModelError::Ok` and line and column zero. On failure, discard the mesh; it may contain a partially parsed prefix. The parser does not modify an existing scene.

## Load and pick

Start the sandbox with `sh examples/sandbox/run.sh` and export the printed
`ZORN_RUNTIME_DIR` in another terminal. This sends the original lantern through
`zorn exec`; the cell itself never reads the file:

```sh
python3 - examples/sandbox/assets/lantern.obj <<'PY' | ./compiler/target/debug/zorn exec sandbox -
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
print('state.models.inbox.name = string_from(' + json.dumps(path.stem) + ');')
print('state.models.inbox.data = string_to_bytes(in string_from(' + json.dumps(path.read_text(encoding="ascii")) + '));')
print('state.models.inbox.transform.position = vec(0.0, 3.0, 5.0);')
print('state.models.inbox.pending = true;')
PY
./compiler/target/debug/zorn --json state sandbox --path models.problem
./compiler/target/debug/zorn --json eval sandbox 'model_index_named(in state.models, in string_from("lantern"))'
```

The next step consumes the inbox. `models.problem` reports `Ok` or a structured
problem without changing previously loaded entities; inspect `models.inbox.pending`
before submitting another request. Names must be nonempty and unique; the scene
holds at most 32 imported models. Each entity retains its name, transform,
material, mesh and stable ID. IDs start at 1000 and are written into `image.ids`.
Use `zorn call sandbox pick FRAME X Y` to get an accepted frame's model name
and entity/material paths, and `pick_name FRAME ID OFFSET` for further name
pages. `visible FRAME` returns model regions in `model_regions`, indexed by
`ID - 1000`. An accepted frame retains its names until another is accepted.
Empty names, duplicate names and the entity limit use a zero line and column.

## Accepted subset

Each nonempty line contains exactly one `v x y z`, `vn x y z`, or `f corner corner corner ...` record. Spaces, tabs and carriage returns separate tokens; LF terminates a line, and the final LF is optional. `#` starts a comment through the end of the line, including immediately after a token. Empty and comment-only lines are ignored. Record names are case-sensitive; all other OBJ records, including texture coordinates, materials, groups and smoothing directives, are unsupported.

Coordinates are decimal numbers with an optional sign, optional decimal point and optional signed `e` or `E` exponent. At least one digit is required. Values must fit finite binary32; very small values may round to zero. Vertex coordinates are limited to [-10000, 10000] so world-space shading stays bounded. A normal must not round to the zero vector and is normalized on import. Faces have at least three corners, each written either `v` or `v//vn`; texture-coordinate forms are unsupported. Each signed decimal index must be nonzero and refer to an already declared vertex or normal. Positive indices are one-based; negative indices count backward from the current corresponding list. Faces may mix corners with and without normals.

Faces must be planar, convex and nondegenerate, with consistently ordered corners; repeated corners are rejected. Collinear boundary corners are accepted, and zero-area fan triangles are omitted. Geometry is checked in normalized binary64 coordinates: the largest squared cross product from the first edge must be at least `1e-20`, squared plane distance must not exceed `1e-12` times that squared length, and no vertex may lie outside an oriented edge by more than `1e-10` times that squared length. The resulting triangles preserve the input winding.

Limits are 4,194,304 input bytes, 100,000 vertices, 100,000 normals, 256 corners per face and 100,000 output triangles. These limits include repeated faces; a model of 10,000 triangles is supported. Input and output allocations are bounded by these limits; face validation uses at most 256 temporary corners.

The model acceptance test reports 320×180 step times before and after adding
10,000 small overlapping triangles. This stresses triangle traversal rather than
the fill rate of a typical large model.

## Problems

Failures carry a one-based line and byte column. The position is the offending token or record where possible; missing data points to the end of the line, and an oversized input points to 1:1. `Empty` means there are no faces, `Unsupported` an unrecognized record or texture-coordinate corner form, `Syntax` a malformed or incomplete record/index, `Number` an invalid or overflowing coordinate, `Index` a zero, overflowing or out-of-range index, `Limit` a size/count limit, and `Geometry` a zero normal or invalid face. `Duplicate` is reserved for the scene's name acceptance; the parser does not reject duplicate records or faces.
