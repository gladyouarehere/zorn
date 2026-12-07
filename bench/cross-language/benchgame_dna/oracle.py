"""Independent, deliberately simple oracle and immutable Benchmarks Game tables."""
from decimal import Decimal, ROUND_CEILING
import hashlib

IM = 139968
ALU = (b"GGCCGGGCGCGGTGGCTCACGCCTGTAATCCCAGCACTTTGG"
       b"GAGGCCGAGGCGGGCGGATCACCTGAGGTCAGGAGTTCGAGA"
       b"CCAGCCTGGCCAACATGGTGAAACCCCGTCTCTACTAAAAAT"
       b"ACAAAAATTAGCCGGGCGTGGTGGCGCGCGCCTGTAATCCCA"
       b"GCTACTCGGGAGGCTGAGGCAGGAGAATCGCTTGAACCCGGG"
       b"AGGCGGAGGTTGCAGTGAGCCGAGATCGCGCCACTGCACTCC"
       b"AGCCTGGGCGACAGAGCGAGACTCCGTCTCAAAAA")
HEADERS = (b">ONE Homo sapiens alu\n", b">TWO IUB ambiguity codes\n",
           b">THREE Homo sapiens frequency\n")
IUB = tuple(zip(b"acgtBDHKMNRSVWY", map(Decimal, (
    ".27", ".12", ".12", ".27", ".02", ".02", ".02", ".02", ".02", ".02", ".02", ".02", ".02", ".02", ".02"))))
HOMO = tuple(zip(b"acgt", map(Decimal, (".3029549426680", ".1979883004921", ".1975473066391", ".3015094502008"))))
FROM = b"ACGTUMRWSYKVHDBNacgtumrwsykvhdbn"
TO = b"TGCAAKYWSRMBDHVNTGCAAKYWSRMBDHVN"


def thresholds(distribution):
    total = Decimal(0)
    result = []
    for char, probability in distribution:
        total += probability
        result.append((int((total * IM).to_integral_value(rounding=ROUND_CEILING)), char))
    assert result[-1][0] == IM
    return result


def lookup(distribution):
    """Lookup equivalent of comparing exact cumulative probabilities with seed/IM."""
    out = bytearray()
    previous = 0
    for end, char in thresholds(distribution):
        out.extend(bytes([char]) * (end - previous))
        previous = end
    assert len(out) == IM
    return bytes(out)


def config():
    complement = bytearray(256)
    for a, b in zip(FROM, TO):
        complement[a] = b
    return ALU + complement + b"".join(HEADERS)


def wrap(data):
    return b"".join(data[i:i + 60] + b"\n" for i in range(0, len(data), 60))


def fasta(base_count):
    # The official 2n/3n/5n split, with the final record carrying the remainder
    # so the requested working set is exactly base_count bases.
    n = base_count // 10
    lengths = (2 * n, 3 * n, base_count - 5 * n)
    first = (ALU * ((lengths[0] + len(ALU) - 1) // len(ALU)))[:lengths[0]]
    records = [first]
    seed = 42
    for length, distribution in zip(lengths[1:], (IUB, HOMO)):
        table = lookup(distribution)
        bases = bytearray(length)
        for i in range(length):
            seed = (seed * 3877 + 29573) % IM
            bases[i] = table[seed]
        records.append(bases)
    return b"".join(h + wrap(record) for h, record in zip(HEADERS, records))


def revcomp(data):
    """Line-oriented oracle, independent of the ports' backwards byte scan."""
    complement = bytes.maketrans(FROM, TO)
    output = []
    header = None
    lines = []
    for line in data.splitlines():
        if line.startswith(b">"):
            if header is not None:
                output.extend((header + b"\n", wrap(b"".join(lines)[::-1].translate(complement))))
            header, lines = line, []
        else:
            if header is None or any(c not in FROM for c in line):
                raise ValueError("invalid FASTA")
            lines.append(line)
    if header is not None:
        output.extend((header + b"\n", wrap(b"".join(lines)[::-1].translate(complement))))
    return b"".join(output)


def sha(data):
    return hashlib.sha256(data).hexdigest()
