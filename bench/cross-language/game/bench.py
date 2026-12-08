#!/usr/bin/env python3
"""Bitboard game search and bit-parallel Life implementations for Python."""
import json
from pathlib import Path
import sys
import time
import oracle

MASK = 0xffffffff


def move(mask, col):
    shift = col * 7
    return (mask + (1 << shift)) & (63 << shift)


def won(board):
    for shift in (1, 7, 6, 8):
        pair = board & (board >> shift)
        if pair & (pair >> (2 * shift)):
            return True
    return False


def play(board, bit):
    cur, opp, mask = board
    return opp, cur | bit, mask | bit


def initial(fixture):
    board = (0, 0, 0)
    for col in oracle.FIXTURES[fixture]:
        board = play(board, move(board[2], col))
    return board


def alpha_beta(depth, fixture):
    board = initial(fixture)
    nodes = 1
    def search(b, remaining, alpha, beta):
        nonlocal nodes
        nodes += 1
        if not remaining:
            return 0
        best = -9999
        for col in range(7):
            bit = move(b[2], col)
            if not bit:
                continue
            value = (100 + remaining if won(b[0] | bit)
                     else -search(play(b, bit), remaining - 1, -beta, -alpha))
            best = max(best, value)
            alpha = max(alpha, value)
            if alpha >= beta:
                break
        return 0 if best == -9999 else best
    scores = []
    for col in range(7):
        bit = move(board[2], col)
        scores.append(-9999 if not bit else 100 + depth if won(board[0] | bit)
                      else -search(play(board, bit), depth - 1, -10000, 10000))
    return {"nodes": nodes, "best": max(range(7), key=lambda c: scores[c]), "scores": scores,
            "visits": [0] * 7, "points": [0] * 7}


def mcts(iterations, fixture):
    tree = [{"board": initial(fixture), "parent": 0, "children": [0] * 7,
             "visits": 0, "points": 0, "depth": 0, "terminal": 0}]
    seed = oracle.SEED
    for _ in range(iterations):
        index = 0
        while not tree[index]["terminal"]:
            node = tree[index]
            for col in range(7):
                bit = move(node["board"][2], col)
                if bit and not node["children"][col]:
                    board = play(node["board"], bit)
                    depth = node["depth"]
                    terminal = (1 if depth % 2 else 3) if won(node["board"][0] | bit) else (
                        0 if any(move(board[2], c) for c in range(7)) else 2)
                    child = len(tree)
                    node["children"][col] = child
                    tree.append({"board": board, "parent": index, "children": [0] * 7,
                                 "visits": 0, "points": 0, "depth": depth + 1, "terminal": terminal})
                    index = child
                    break
            else:
                best, chosen = -1, 0
                for child in node["children"]:
                    if child:
                        other = tree[child]
                        gain = (2 * other["visits"] - other["points"] if node["depth"] % 2
                                else other["points"])
                        value = (gain * 1000000 // other["visits"] +
                                 node["visits"] * 1000000 // other["visits"])
                        if value > best:
                            best, chosen = value, child
                index = chosen
                continue
            break
        node = tree[index]
        if node["terminal"]:
            points = node["terminal"] - 1
        else:
            board, depth = node["board"], node["depth"]
            while True:
                available = [c for c in range(7) if move(board[2], c)]
                if not available:
                    points = 1
                    break
                seed = oracle.random_next(seed)
                bit = move(board[2], available[seed % len(available)])
                if won(board[0] | bit):
                    points = 0 if depth % 2 else 2
                    break
                board = play(board, bit)
                depth += 1
        while True:
            tree[index]["visits"] += 1
            tree[index]["points"] += points
            if not index:
                break
            index = tree[index]["parent"]
    children = tree[0]["children"]
    visits = [tree[c]["visits"] if c else 0 for c in children]
    points = [tree[c]["points"] if c else 0 for c in children]
    return {"nodes": len(tree), "best": max(range(7), key=lambda c: visits[c]),
            "scores": [0] * 7, "visits": visits, "points": points}


def life(generations, size):
    stride = size // 32
    length = stride * size
    a = [0] * length
    b = [0] * length
    seed = oracle.SEED
    for i in range(length):
        seed = oracle.random_next(seed)
        a[i] = seed
    for _ in range(generations):
        for y in range(size):
            for x in range(stride):
                i = y * stride + x
                above = a[i - stride] if y else 0
                center = a[i]
                below = a[i + stride] if y + 1 < size else 0
                masks = (
                    ((above << 1) | (a[i-stride-1] >> 31 if y and x else 0)) & MASK,
                    above,
                    (above >> 1) | ((a[i-stride+1] << 31) & MASK if y and x+1 < stride else 0),
                    ((center << 1) | (a[i-1] >> 31 if x else 0)) & MASK,
                    (center >> 1) | ((a[i+1] << 31) & MASK if x+1 < stride else 0),
                    ((below << 1) | (a[i+stride-1] >> 31 if y+1 < size and x else 0)) & MASK,
                    below,
                    (below >> 1) | ((a[i+stride+1] << 31) & MASK if y+1 < size and x+1 < stride else 0))
                ones = twos = fours = eights = 0
                for word in masks:
                    c1 = ones & word; ones ^= word
                    c2 = twos & c1; twos ^= c1
                    c3 = fours & c2; fours ^= c2
                    eights ^= c3
                b[i] = twos & ~fours & ~eights & (ones | center)
        a, b = b, a
    return a


def main():
    mode, amount, parameter = map(int, sys.argv[1:4])
    start = time.monotonic_ns()
    if mode == 0:
        result = alpha_beta(amount, parameter)
    elif mode == 1:
        result = mcts(amount, parameter)
    else:
        grid = life(amount, parameter)
        result = {"nodes": 0, "best": 0, "scores": [0] * 7, "visits": [0] * 7, "points": [0] * 7}
    result["elapsed_ns"] = time.monotonic_ns() - start
    if mode == 2:
        Path(sys.argv[4]).write_bytes(b"".join(w.to_bytes(4, "little") for w in grid))
    print(json.dumps(result, separators=(",", ":")))


if __name__ == "__main__":
    main()
