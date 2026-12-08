"""Independent, deliberately scalar reference for the game workloads."""

FIXTURES = ((3, 2, 3, 2, 4, 1, 4, 1), (3, 3, 2, 4, 2, 4))
SEED = 0x12345678


def random_next(seed):
    return (seed * 1664525 + 1013904223) & 0xffffffff


def position(fixture):
    board = [0] * 42
    heights = [0] * 7
    for i, col in enumerate(FIXTURES[fixture]):
        board[heights[col] * 7 + col] = i % 2 + 1
        heights[col] += 1
    return board, heights, len(FIXTURES[fixture]) % 2 + 1


def won(board, x, y, player):
    for dx, dy in ((1, 0), (0, 1), (1, 1), (1, -1)):
        count = 1
        for direction in (-1, 1):
            cx, cy = x + dx * direction, y + dy * direction
            while 0 <= cx < 7 and 0 <= cy < 6 and board[cy * 7 + cx] == player:
                count += 1
                cx += dx * direction
                cy += dy * direction
        if count >= 4:
            return True
    return False


def alpha_beta(depth, fixture):
    board, heights, player = position(fixture)
    nodes = 1

    def search(remaining, turn, alpha, beta):
        nonlocal nodes
        nodes += 1
        if remaining == 0:
            return 0
        best = -9999
        for col in range(7):
            row = heights[col]
            if row == 6:
                continue
            board[row * 7 + col] = turn
            heights[col] += 1
            if won(board, col, row, turn):
                value = 100 + remaining
            else:
                value = -search(remaining - 1, 3 - turn, -beta, -alpha)
            heights[col] -= 1
            board[row * 7 + col] = 0
            best = max(best, value)
            alpha = max(alpha, value)
            if alpha >= beta:
                break
        return 0 if best == -9999 else best

    scores = []
    for col in range(7):
        row = heights[col]
        if row == 6:
            scores.append(-9999)
            continue
        board[row * 7 + col] = player
        heights[col] += 1
        value = 100 + depth if won(board, col, row, player) else -search(depth - 1, 3 - player, -10000, 10000)
        heights[col] -= 1
        board[row * 7 + col] = 0
        scores.append(value)
    return {"nodes": nodes, "best": max(range(7), key=lambda c: scores[c]), "scores": scores,
            "visits": [0] * 7, "points": [0] * 7}


def mcts(iterations, fixture):
    board, heights, player = position(fixture)
    nodes = [{"board": board, "heights": heights, "turn": player, "parent": None,
              "children": [None] * 7, "visits": 0, "points": 0, "terminal": None}]
    seed = SEED
    for _ in range(iterations):
        idx = 0
        while nodes[idx]["terminal"] is None:
            node = nodes[idx]
            for col in range(7):
                if node["heights"][col] < 6 and node["children"][col] is None:
                    child_board = node["board"][:]
                    child_heights = node["heights"][:]
                    row = child_heights[col]
                    child_board[row * 7 + col] = node["turn"]
                    child_heights[col] += 1
                    terminal = (2 if node["turn"] == player else 0) if won(child_board, col, row, node["turn"]) else (1 if sum(child_heights) == 42 else None)
                    child = len(nodes)
                    node["children"][col] = child
                    nodes.append({"board": child_board, "heights": child_heights, "turn": 3 - node["turn"],
                                  "parent": idx, "children": [None] * 7, "visits": 0,
                                  "points": 0, "terminal": terminal})
                    idx = child
                    break
            else:
                candidates = []
                for col, child_idx in enumerate(node["children"]):
                    if child_idx is not None:
                        child = nodes[child_idx]
                        gain = child["points"] if node["turn"] == player else 2 * child["visits"] - child["points"]
                        value = (gain * 1000000) // child["visits"] + (node["visits"] * 1000000) // child["visits"]
                        candidates.append((value, -col, child_idx))
                idx = max(candidates)[2]
                continue
            break
        node = nodes[idx]
        points = node["terminal"]
        if points is None:
            b = node["board"][:]
            h = node["heights"][:]
            turn = node["turn"]
            while True:
                available = [c for c in range(7) if h[c] < 6]
                if not available:
                    points = 1
                    break
                seed = random_next(seed)
                col = available[seed % len(available)]
                row = h[col]
                b[row * 7 + col] = turn
                h[col] += 1
                if won(b, col, row, turn):
                    points = 2 if turn == player else 0
                    break
                turn = 3 - turn
        while idx is not None:
            nodes[idx]["visits"] += 1
            nodes[idx]["points"] += points
            idx = nodes[idx]["parent"]
    root = nodes[0]
    visits = [nodes[c]["visits"] if c is not None else 0 for c in root["children"]]
    points = [nodes[c]["points"] if c is not None else 0 for c in root["children"]]
    return {"nodes": len(nodes), "best": max(range(7), key=lambda c: visits[c]),
            "scores": [0] * 7, "visits": visits, "points": points}


def life_initial(size):
    seed = SEED
    rows = []
    for _ in range(size):
        row = []
        for _ in range(size // 32):
            seed = random_next(seed)
            row.extend((seed >> bit) & 1 for bit in range(32))
        rows.append(row)
    return rows


def life_scalar(size, generations):
    rows = life_initial(size)
    for _ in range(generations):
        next_rows = [[0] * size for _ in range(size)]
        for y in range(size):
            for x in range(size):
                n = sum(rows[yy][xx] for yy in range(max(0, y - 1), min(size, y + 2))
                        for xx in range(max(0, x - 1), min(size, x + 2)) if (xx, yy) != (x, y))
                next_rows[y][x] = int(n == 3 or (n == 2 and rows[y][x]))
        rows = next_rows
    return bytes(sum(row[x + b] << b for b in range(8)) for row in rows for x in range(0, size, 8))


def life_bits(size, generations):
    """Independent row-wide integer oracle; cell order is little-endian bits."""
    seed = SEED
    rows = []
    for _ in range(size):
        value = 0
        for offset in range(0, size, 32):
            seed = random_next(seed)
            value |= seed << offset
        rows.append(value)
    width_mask = (1 << size) - 1
    for _ in range(generations):
        following = []
        for y, center in enumerate(rows):
            above = rows[y - 1] if y else 0
            below = rows[y + 1] if y + 1 < size else 0
            neighbors = (above << 1, above, above >> 1, center << 1, center >> 1,
                         below << 1, below, below >> 1)
            low = high = overflow = 0
            for word in neighbors:
                carry = low & word
                low ^= word
                carry2 = high & carry
                high ^= carry
                overflow |= carry2
            following.append((high & ~overflow & (low | center)) & width_mask)
        rows = following
    return b"".join(row.to_bytes(size // 8, "little") for row in rows)
