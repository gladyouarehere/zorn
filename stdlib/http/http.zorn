pub enum Parse { More, Ready, Invalid, TooLarge }

pub struct Request {
    data: Bytes,
    used: usize,
    target_start: usize,
    target_end: usize,
    is_get: bool,
    state: usize,
    part_start: usize,
    version_pos: usize,
    http11: bool,
    host_seen: bool,
    host_value: bool,
    value_nonempty: bool,
}

pub fn new() -> Request {
    let mut data = bytes_new();
    for i in 0usize..8192usize {
        bytes_push(inout data, 0);
    }
    return Request {
        data: move data, used: 0, target_start: 0, target_end: 0,
        is_get: false, state: 0, part_start: 0, version_pos: 0,
        http11: false, host_seen: false, host_value: false, value_nonempty: false,
    };
}

fn token(c: u8) -> bool {
    return (c >= 48 && c <= 57) || (c >= 65 && c <= 90) ||
        (c >= 97 && c <= 122) || c == 33 || c == 35 || c == 36 ||
        c == 37 || c == 38 || c == 39 || c == 42 || c == 43 ||
        c == 45 || c == 46 || c == 94 || c == 95 || c == 96 ||
        c == 124 || c == 126;
}

fn name_is(in data: Bytes, start: usize, end: usize, expected: [u8; 17], length: usize) -> bool {
    if end - start != length {
        return false;
    }
    for i in 0usize..length {
        let mut c = bytes_get(in data, start + i);
        if c >= 65 && c <= 90 {
            c = c + 32;
        }
        if c != expected[i] {
            return false;
        }
    }
    return true;
}

pub fn consume(inout request: Request, count: usize) -> Parse {
    if request.state == 10 { return Parse::Invalid; }
    if request.state == 11 { return Parse::TooLarge; }
    if count > 8192 - request.used {
        request.state = 10;
        return Parse::Invalid;
    }
    if request.state == 9 {
        if count == 0 { return Parse::Ready; }
        request.state = 10;
        return Parse::Invalid;
    }
    let start = request.used;
    request.used = request.used + count;
    let version = [72u8, 84u8, 84u8, 80u8, 47u8, 49u8, 46u8];
    for i in start..request.used {
        let c = bytes_get(in request.data, i);
        if request.state == 0 {
            if c == 32 && i > 0 {
                request.is_get = i == 3 && bytes_get(in request.data, 0) == 71 &&
                    bytes_get(in request.data, 1) == 69 && bytes_get(in request.data, 2) == 84;
                request.target_start = i + 1;
                request.state = 1;
            } else if !token(c) {
                request.state = 10;
                return Parse::Invalid;
            }
        } else if request.state == 1 {
            if i == request.target_start && c != 47 {
                request.state = 10;
                return Parse::Invalid;
            }
            if c == 32 {
                request.target_end = i;
                request.state = 2;
            } else if c < 33 || c > 126 {
                request.state = 10;
                return Parse::Invalid;
            }
        } else if request.state == 2 {
            if request.version_pos < 7 {
                if c != version[request.version_pos] {
                    request.state = 10;
                    return Parse::Invalid;
                }
                request.version_pos = request.version_pos + 1;
            } else if c == 48 || c == 49 {
                request.http11 = c == 49;
                request.state = 3;
            } else {
                request.state = 10;
                return Parse::Invalid;
            }
        } else if request.state == 3 {
            if c != 13 { request.state = 10; return Parse::Invalid; }
            request.state = 12;
        } else if request.state == 12 {
            if c != 10 { request.state = 10; return Parse::Invalid; }
            request.state = 4;
        } else if request.state == 4 {
            if c == 13 {
                request.state = 8;
            } else if token(c) {
                request.part_start = i;
                request.state = 5;
            } else {
                request.state = 10;
                return Parse::Invalid;
            }
        } else if request.state == 5 {
            if c == 58 {
                let host = [104u8, 111u8, 115u8, 116u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8];
                let length = [99u8, 111u8, 110u8, 116u8, 101u8, 110u8, 116u8, 45u8, 108u8, 101u8, 110u8, 103u8, 116u8, 104u8, 0u8, 0u8, 0u8];
                let transfer = [116u8, 114u8, 97u8, 110u8, 115u8, 102u8, 101u8, 114u8, 45u8, 101u8, 110u8, 99u8, 111u8, 100u8, 105u8, 110u8, 103u8];
                if name_is(in request.data, request.part_start, i, length, 14) ||
                    name_is(in request.data, request.part_start, i, transfer, 17) {
                    request.state = 10;
                    return Parse::Invalid;
                }
                request.host_value = name_is(in request.data, request.part_start, i, host, 4);
                if request.host_value {
                    if request.host_seen { request.state = 10; return Parse::Invalid; }
                    request.host_seen = true;
                }
                request.value_nonempty = false;
                request.state = 6;
            } else if !token(c) {
                request.state = 10;
                return Parse::Invalid;
            }
        } else if request.state == 6 {
            if c == 13 {
                if request.host_value && !request.value_nonempty {
                    request.state = 10;
                    return Parse::Invalid;
                }
                request.state = 7;
            } else if c == 9 || (c >= 32 && c <= 126) {
                if c != 9 && c != 32 { request.value_nonempty = true; }
            } else {
                request.state = 10;
                return Parse::Invalid;
            }
        } else if request.state == 7 {
            if c != 10 { request.state = 10; return Parse::Invalid; }
            request.state = 4;
        } else if request.state == 8 {
            if c != 10 || (request.http11 && !request.host_seen) || i + 1 != request.used {
                request.state = 10;
                return Parse::Invalid;
            }
            request.state = 9;
            return Parse::Ready;
        }
    }
    if request.used == 8192 {
        request.state = 11;
        return Parse::TooLarge;
    }
    return Parse::More;
}
