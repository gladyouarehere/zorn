"""Deterministic UTF-8 benchmark inputs and independent correctness oracles.

The generators produce exact byte lengths without cutting UTF-8 scalars or records.
All timed implementations consume these very same bytes. See README.md for the
accepted CSV/log profiles and checksum definitions.
"""

import csv
import io
import re

MIB = 1024 * 1024
NEEDLE = b"needle"
SCRIPTS = "café-Ελλάδα-Русский-العربية-日本語-🙂-e\u0301"

TEXT_ASCII = b"alpha needle, beta and another needle. | newline\n"
TEXT_UNICODE = ("alpha needle, " + SCRIPTS + " | newline\n").encode("utf-8")
CSV_ASCII = b'alpha,"quoted, field","a""b","line1\r\nline2"\r\n'
CSV_UNICODE = (SCRIPTS + ',"quoted, field","a""b","line1\r\nline2"\r\n').encode("utf-8")
CSV_PREFIX, CSV_SUFFIX = b"a,b,c,", b"\r\n"
LOG_ASCII = b'127.0.0.1 - user [06/Dec/2026:12:34:56 +0000] "GET /ascii HTTP/1.1" 200 1234\n'
LOG_UNICODE = ('127.0.0.1 - user [06/Dec/2026:12:34:56 +0000] "GET /' + SCRIPTS + ' HTTP/1.1" 200 1234\n').encode("utf-8")
LOG_PREFIX = b'127.0.0.1 - u [t] "GET /'
LOG_SUFFIX = b' HTTP/1.1" 200 1234\n'
LOG_RE = re.compile(
    r'(?P<ip>[0-9]{1,3}(?:\.[0-9]{1,3}){3}) - (?P<user>[^ \r\n]+) '
    r'\[(?P<date>[^\[\]\r\n]+)\] "(?P<method>[A-Z]+) (?P<path>[^ \r\n]+) '
    r'HTTP/1\.1" (?P<status>[0-9]{3}) (?P<bytes>[0-9]+)\n'
)


def corpus(kind, size, multilingual):
    """Return an exact-size valid corpus, or reject an unrepresentable size."""
    if size < 0:
        raise ValueError("negative corpus size")
    if kind == "text":
        record = TEXT_UNICODE if multilingual else TEXT_ASCII
        count, rest = divmod(size, len(record))
        # Padding is ASCII, so no scalar can be split.
        return record * count + b"x" * rest
    if kind == "csv":
        record = CSV_UNICODE if multilingual else CSV_ASCII
        prefix, suffix = CSV_PREFIX, CSV_SUFFIX
    elif kind == "log":
        record = LOG_UNICODE if multilingual else LOG_ASCII
        prefix, suffix = LOG_PREFIX, LOG_SUFFIX
    else:
        raise ValueError("unknown corpus kind")
    minimum = len(prefix) + len(suffix)
    if size < minimum:
        raise ValueError("size is too small to hold one complete record")
    count, rest = divmod(size, len(record))
    if 0 < rest < minimum:
        count -= 1
        rest += len(record)
    tail = prefix + b"x" * (rest - minimum) + suffix if rest else b""
    result = record * count + tail
    assert len(result) == size
    return result


def malformed(data):
    """Replace the last byte with an illegal lead byte, forcing a near-full scan."""
    if not data:
        raise ValueError("cannot corrupt empty input")
    return data[:-1] + b"\xff"


def strict_csv(text):
    """Enforce the benchmark's RFC 4180 profile before stdlib CSV decoding."""
    # Python's CSV reader alone permits an unescaped quote in an unquoted field.
    START, UNQUOTED, QUOTED, CLOSED = range(4)
    state, pos, fields, records = START, 0, 1, 0
    while pos < len(text):
        c = text[pos]
        if state == QUOTED:
            if c == '"':
                if pos + 1 < len(text) and text[pos + 1] == '"':
                    pos += 1
                else:
                    state = CLOSED
            elif (ord(c) < 32 and c not in '\r\n') or ord(c) == 127:
                raise ValueError("control character in CSV field")
        elif c == ',':
            fields += 1
            state = START
        elif c == '\r' and pos + 1 < len(text) and text[pos + 1] == '\n':
            if fields != 4:
                raise ValueError("CSV record does not have four fields")
            fields, records, state = 1, records + 1, START
            pos += 1
        elif c in '\r\n' or state == CLOSED:
            raise ValueError("invalid CSV separator or trailing quoted field")
        elif c == '"':
            if state != START:
                raise ValueError("quote in unquoted CSV field")
            state = QUOTED
        elif ord(c) < 32 or ord(c) == 127:
            raise ValueError("control character in CSV field")
        else:
            state = UNQUOTED
        pos += 1
    if state == QUOTED:
        raise ValueError("unterminated quoted CSV field")
    # A final record without CRLF is permitted; an empty file has no records.
    if state != START or fields != 1:
        if fields != 4:
            raise ValueError("CSV record does not have four fields")
        records += 1
    return records


def oracle(operation, data):
    """Return (accepted, checksum); invalid UTF-8 never reaches any operation."""
    try:
        text = data.decode("utf-8", errors="strict")
    except UnicodeDecodeError:
        return False, 0
    if operation == "validate":
        return True, len(data)
    if operation == "find":
        total = count = pos = 0
        while True:
            at = data.find(NEEDLE, pos)
            if at < 0:
                break
            total += at
            count += 1
            pos = at + len(NEEDLE)
        return True, total + count * 257
    if operation == "slice":
        total = pos = 0
        while pos < len(data):
            end = min(pos + 4096, len(data))
            while end < len(data) and (data[end] & 0xC0) == 0x80:
                end += 1
            part = data[pos:end]
            total += len(part) + part[0]
            pos = end
        return True, total
    if operation == "codepoints":
        return True, sum(map(ord, text))
    if operation == "csv":
        expected_records = strict_csv(text)
        checksum = fields = records = 0
        for row in csv.reader(io.StringIO(text, newline=""), strict=True):
            if len(row) != 4:
                raise ValueError("CSV record does not have four fields")
            checksum += sum(sum(value.encode("utf-8")) for value in row)
            fields += len(row)
            records += 1
        if records != expected_records:
            raise ValueError("CSV parser disagrees with structural validator")
        return True, checksum + fields * 13 + records * 257
    if operation == "log":
        checksum = 0
        if text and not text.endswith('\n'):
            raise ValueError("unterminated access-log record")
        for record in text[:-1].split('\n') if text else ():
            line = record + '\n'
            match = LOG_RE.fullmatch(line)
            if not match or any(int(part) > 255 for part in match["ip"].split('.')):
                raise ValueError("invalid access-log record")
            status = int(match["status"])
            if not 100 <= status <= 599:
                raise ValueError("invalid access-log status")
            digits = match["bytes"].lstrip('0') or '0'
            if len(digits) > 10 or int(digits) > 0xFFFFFFFF:
                raise ValueError("access-log byte count does not fit u32")
            count = int(digits)
            checksum += sum(line.encode("utf-8")) + 257 + status * 13 + count
        return True, checksum
    raise ValueError("unknown operation")
