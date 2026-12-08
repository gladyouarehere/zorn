"""Independent recursive-partition tree and direct-force controls for physics."""
import math


def partition(ids, a, b, mass, x0=0.0, y0=0.0, width=1.0):
    # Partition a whole set at once, rather than inserting one body at a time.
    # Accumulate in input order so the strict floating-point comparison is useful.
    total = mx = my = 0.0
    for i in ids:
        total += mass[i]
        mx += mass[i] * a[i]
        my += mass[i] * b[i]
    if len(ids) == 1:
        return (x0, y0, width, total, mx, my, ids[0], ())
    half = width * 0.5
    groups = [[], [], [], []]
    for i in ids:
        q = (1 if a[i] >= x0 + half else 0) + (2 if b[i] >= y0 + half else 0)
        groups[q].append(i)
    if half == 0.0:
        raise ValueError('coincident body coordinates')
    children = tuple(partition(group, a, b, mass, x0 + (half if q % 2 else 0.0),
                               y0 + (half if q >= 2 else 0.0), half)
                     for q, group in enumerate(groups) if group)
    return (x0, y0, width, total, mx, my, -2, children)


def acceleration(node, i, a, b, result):
    x0, y0, width, mass, mx, my, body, children = node
    if body == i:
        return
    cx, cy = mx / mass, my / mass
    if body >= 0:
        cx, cy = a[body], b[body]
    dx, dy = cx - a[i], cy - b[i]
    dist2 = dx * dx + dy * dy
    contains = a[i] >= x0 and a[i] < x0 + width and b[i] >= y0 and b[i] < y0 + width
    if body >= 0 or (not contains and width * width < 0.25 * dist2):
        softened = dist2 + 0.0001
        scale = mass / (softened * math.sqrt(softened))
        result[0] += dx * scale
        result[1] += dy * scale
    else:
        for child in children:
            acceleration(child, i, a, b, result)


def direct_forces(a, b, mass):
    """Independent O(n²) softened gravity for small accuracy controls."""
    result = []
    for i in range(len(a)):
        x = y = 0.0
        for j in range(len(a)):
            if i == j:
                continue
            dx, dy = a[j] - a[i], b[j] - b[i]
            softened = dx * dx + dy * dy + 0.0001
            scale = mass[j] / (softened * math.sqrt(softened))
            x += dx * scale
            y += dy * scale
        result.append((x, y))
    return result


def simulate(v):
    a, b, vx, vy, mass = [list(values) for values in v[:5]]
    count = len(a)
    for _ in range(3):
        if not all(0.0 <= x < 1.0 and 0.0 <= y < 1.0 for x, y in zip(a, b)):
            raise ValueError('body escaped the root square')
        root = partition(list(range(count)), a, b, mass)
        forces = []
        for i in range(count):
            result = [0.0, 0.0]
            acceleration(root, i, a, b, result)
            forces.append(result)
        for i, (fx, fy) in enumerate(forces):
            vx[i] += fx * 0.0001
            vy[i] += fy * 0.0001
            a[i] += vx[i] * 0.0001
            b[i] += vy[i] * 0.0001
    return a + b + vx + vy
