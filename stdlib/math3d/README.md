# math3d

`math3d` is a deterministic Zorn library for 3D calculations. Add
`stdlib/math3d/math3d.zornproj` to a project's `libraries` list and write
`import math3d;`. It uses ordinary scalar operations and has no capabilities,
platform imports, hidden state, or allocations.

`Vec2`, `Vec3`, and `Vec4` have `x`, `y`, `z`, and `w` fields as applicable.
Each provides `vecN_add`, `vecN_sub`, `vecN_scale`, `vecN_dot`, `vecN_length`,
and `vecN_normalize`. Normalizing a zero vector returns a zero vector. Length
and normalization accumulate in binary64, so finite binary32 components do not
overflow or underflow during normalization. The returned length can overflow
when the exact length exceeds binary32. `vec2_cross` returns the scalar 2D
determinant; `vec3_cross` is the usual right-handed cross product;
`vec4_cross(a, b, c)` is the oriented 4D triple cross product satisfying
`dot(vec4_cross(a,b,c), d) = det(a,b,c,d)`.

`Mat4.values` is a row-major array of 16 `f32` values. Matrices multiply column
vectors, with translations at indices 3, 7, and 11. `mat4_mul`,
`mat4_transpose`, and `mat4_inverse_rigid` implement multiplication, transpose,
and inversion for an orthonormal affine transform. `mat4_perspective` accepts
a vertical field of view in radians, aspect ratio, near and far distances,
and constructs a right-handed projection with normalized depth in `[-1, 1]`.
`mat4_look_at` builds a right-handed view matrix. `mat4_transform_point`
applies the homogeneous perspective divide; `mat4_transform_direction` uses
w=0 and does not divide. Degenerate inputs use ordinary IEEE arithmetic, so a
zero divisor can produce an infinity or NaN.

`Quat` stores `(x, y, z, w)` with identity `(0, 0, 0, 1)`.
`quat_axis_angle` accepts radians and normalizes its axis; a zero axis gives
the identity. `quat_mul` is the Hamilton product and `quat_rotate` expects a
unit quaternion. `quat_nlerp` and `quat_slerp` take unit quaternions, choose
the shortest path, and normalize the result. They accept interpolation
parameters outside `[0, 1]` as extrapolation.

The transcendental functions return `f32`. Their maximum absolute errors are:

| Function | Domain | Maximum absolute error |
| --- | --- | --- |
| `sin`, `cos` | all finite `f32` inputs | `1e-6` |
| `atan2(y, x)` | all finite `f32` pairs, including signed zeros | `5e-7` |
| `exp` | `x` in `[-4, 4]` | `1e-5` |
| `pow` | `x` in `[0.5, 2]`, `y` in `[-3, 3]` | `2e-6` |

Accuracy outside the listed `exp` and `pow` domains is not bounded here. The
functions still accept every finite binary32 input. Negative bases in `pow`
require an integral exponent; other real-domain errors return NaN. Infinite
or NaN arguments to these transcendental functions return NaN, including
`exp(-infinity)`. Finite overflow and underflow produce IEEE infinities and
zeros. The trigonometric functions use a 192-bit fixed-point reciprocal of
`2*pi` to reduce large binary32 angles before evaluating their polynomials in
binary64; no host math imports are required. The implementation uses the
language's no-contraction floating-point contract.

`hash(seed, x, y)` is a stateless, wrapping 32-bit integer hash. `random`
returns its high 24 bits as a value in `[0, 1)`. `noise2(seed, x, y)` smoothly
interpolates these values on a 2D integer lattice and returns a value in
`[0, 1]`; the lattice wraps every `2^32` units along either axis. All finite
binary32 coordinates are accepted, including those outside the integer cast
range; a nonfinite coordinate returns NaN. Reuse a seed to reproduce terrain.

Floating-point vector, matrix, and quaternion arithmetic follows IEEE rules:
nonfinite inputs produce nonfinite result components. The library
performs no unchecked float-to-integer casts, division by integer zero, or
out-of-range shifts. It introduces no language features, layout rules, effects,
or capabilities; its values remain ordinary copyable Zorn structs. The
independent reference generator and end-to-end checks are in
`tests/e2e/linux-language/math3d/`.
