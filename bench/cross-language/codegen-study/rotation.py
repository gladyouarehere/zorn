"""Balanced forward and reverse benchmark order."""


def balanced_order(labels, round_number):
    if not labels:
        raise ValueError("a benchmark rotation needs at least one variant")
    cycle, offset = divmod(round_number, len(labels))
    order = labels if cycle % 2 == 0 else labels[::-1]
    return order[offset:] + order[:offset]
