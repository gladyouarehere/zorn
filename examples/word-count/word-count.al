import textmap;

struct FileDir { unused: u8 }
struct File { unused: u8 }

extern "C" fn al_files_root() caps [files] -> Handle<FileDir>;
extern "C" fn al_files_dir_open(dir: Handle<FileDir>, in name: Bytes) caps [files] -> Handle<FileDir>;
extern "C" fn al_files_open(dir: Handle<FileDir>, in name: Bytes, flags: u32) caps [files] -> Handle<File>;
extern "C" fn al_files_open_error(dir: Handle<FileDir>) caps [files] -> i64;
extern "C" fn al_files_read(file: Handle<File>, inout buffer: Bytes, start: usize, count: usize) caps [files] -> i64;
extern "C" fn al_files_close(file: Handle<File>) caps [files] -> bool;
extern "C" fn al_files_dir_close(dir: Handle<FileDir>) caps [files] -> bool;
extern "C" fn al_stdin_read(inout buffer: Bytes, start: usize, count: usize) caps [stdin] -> i64;
extern "C" fn al_stdout_write(in buffer: Bytes, start: usize, count: usize) caps [stdout] -> i64;
extern "C" fn al_stderr_write(in buffer: Bytes, start: usize, count: usize) caps [stderr] -> i64;
extern "C" fn al_stdout_wait_writable(timeout_ms: u32) caps [stdout] -> i64;
extern "C" fn al_stderr_wait_writable(timeout_ms: u32) caps [stderr] -> i64;

enum Input { Stdin, File(Handle<File>) }

struct OpenResult {
    file: Handle<File>,
    ok: bool,
}

struct Scanner {
    counts: textmap::Map,
    word: String,
    scalar: u32,
    minimum: u32,
    remaining: u32,
}

fn open_file(in path: Bytes) caps [files] -> OpenResult {
    let mut dir = al_files_root();
    let mut component = bytes_new();
    for i in 0..bytes_len(in path) {
        let b = bytes_get(in path, i);
        if b == 47 {
            let next = al_files_dir_open(dir, in component);
            let failed = al_files_open_error(dir) != 0;
            al_files_dir_close(dir);
            dir = next;
            if failed { break; }
            bytes_clear(inout component);
        } else {
            bytes_push(inout component, b);
        }
    }
    let file = al_files_open(dir, in component, 1);
    let ok = al_files_open_error(dir) == 0;
    al_files_dir_close(dir);
    return OpenResult { file: file, ok: ok };
}

fn write_all(in data: Bytes, stdout: bool) caps [stderr, stdout] -> bool {
    let mut offset = 0usize;
    let mut retries = 0u32;
    while offset < bytes_len(in data) {
        let mut written = 0i64;
        if stdout {
            written = al_stdout_write(in data, offset, bytes_len(in data) - offset);
        } else {
            written = al_stderr_write(in data, offset, bytes_len(in data) - offset);
        }
        if written == -4 { continue; }
        if written == -11 {
            // Another writer may use the available space before we retry.
            if retries == 8 { return false; }
            retries += 1;
            let mut ready = 0i64;
            if stdout {
                ready = al_stdout_wait_writable(5000);
            } else {
                ready = al_stderr_wait_writable(5000);
            }
            if ready != 1 && ready != -4 { return false; }
            continue;
        }
        if written <= 0 { return false; }
        offset += cast<usize>(written);
        retries = 0;
    }
    return true;
}

fn complain(in message: String) caps [stderr, stdout] -> void {
    let data = string_to_bytes(in message);
    write_all(in data, false);
}

fn whitespace(c: u32) -> bool {
    return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xA0
        || c == 0x1680 || (c >= 0x2000 && c <= 0x200A)
        || c == 0x2028 || c == 0x2029 || c == 0x202F || c == 0x205F || c == 0x3000;
}

fn finish_word(inout scanner: Scanner) -> void {
    if string_len(in scanner.word) == 0 { return; }
    match textmap::index(in scanner.counts, in scanner.word) {
        Some(i) => {
            scanner.counts.entries[i].value += 1;
            string_clear(inout scanner.word);
        }
        None => {
            let mut word = string_new();
            swap(inout word, inout scanner.word);
            textmap::insert(inout scanner.counts, textmap::Entry { key: move word, value: 1 });
        }
    }
}

fn accept_scalar(inout scanner: Scanner, c: u32) -> void {
    if whitespace(c) {
        finish_word(inout scanner);
    } else {
        string_push_char(inout scanner.word, c);
    }
}

fn scan_byte(inout scanner: Scanner, byte: u8) -> bool {
    let b = cast<u32>(byte);
    if scanner.remaining != 0 {
        if b < 0x80 || b > 0xBF { return false; }
        scanner.scalar = (scanner.scalar << 6) | (b & 0x3F);
        scanner.remaining -= 1;
        if scanner.remaining == 0 {
            let c = scanner.scalar;
            if c < scanner.minimum || c > 0x10FFFF || (c >= 0xD800 && c <= 0xDFFF) {
                return false;
            }
            accept_scalar(inout scanner, c);
        }
        return true;
    }
    if b < 0x80 {
        accept_scalar(inout scanner, b);
    } else if b >= 0xC2 && b <= 0xDF {
        scanner.scalar = b & 0x1F;
        scanner.minimum = 0x80;
        scanner.remaining = 1;
    } else if b >= 0xE0 && b <= 0xEF {
        scanner.scalar = b & 0x0F;
        scanner.minimum = 0x800;
        scanner.remaining = 2;
    } else if b >= 0xF0 && b <= 0xF4 {
        scanner.scalar = b & 0x07;
        scanner.minimum = 0x10000;
        scanner.remaining = 3;
    } else {
        return false;
    }
    return true;
}

fn read_chunk(input: Input, inout buffer: Bytes) caps [files, stdin] -> i64 {
    match input {
        Input::Stdin => { return al_stdin_read(inout buffer, 0, bytes_len(in buffer)); }
        Input::File(file) => { return al_files_read(file, inout buffer, 0, bytes_len(in buffer)); }
    }
}

// 0 is success, 1 is an I/O failure, and 2 is malformed UTF-8.
fn read_input(input: Input, inout scanner: Scanner) caps [files, stdin] -> u8 {
    let mut buffer = bytes_new();
    for _i in 0..4096usize { bytes_push(inout buffer, 0); }
    while true {
        let n = read_chunk(input, inout buffer);
        if n == -4 { continue; }
        if n < 0 { return 1; }
        if n == 0 { break; }
        for i in 0..cast<usize>(n) {
            if !scan_byte(inout scanner, bytes_get(in buffer, i)) { return 2; }
        }
    }
    if scanner.remaining != 0 { return 2; }
    finish_word(inout scanner);
    return 0;
}

fn sift(in counts: textmap::Map, inout order: Seq<usize>, start: usize, end: usize) -> void {
    let mut parent = start;
    while parent < end / 2 {
        let mut child = parent * 2 + 1;
        if child + 1 < end && string_cmp(in counts.entries[order[child]].key, in counts.entries[order[child + 1]].key) < 0 {
            child += 1;
        }
        if string_cmp(in counts.entries[order[parent]].key, in counts.entries[order[child]].key) >= 0 { return; }
        let previous = order[parent];
        order[parent] = order[child];
        order[child] = previous;
        parent = child;
    }
}

fn sorted_order(in counts: textmap::Map) -> Seq<usize> {
    let mut order: Seq<usize> = seq_new();
    let length = textmap::len(in counts);
    for i in 0..length { seq_push(inout order, i); }
    let mut start = length / 2;
    while start > 0 {
        start -= 1;
        sift(in counts, inout order, start, length);
    }
    let mut end = length;
    while end > 1 {
        end -= 1;
        let previous = order[0];
        order[0] = order[end];
        order[end] = previous;
        sift(in counts, inout order, 0, end);
    }
    return move order;
}

fn print_counts(in counts: textmap::Map) caps [stderr, stdout] -> bool {
    let order = sorted_order(in counts);
    for i in 0..seq_len(in order) {
        let index = order[i];
        let mut line = string_to_bytes(in counts.entries[index].key);
        bytes_push(inout line, 9);
        let mut digits = [0u8; 20];
        let mut used = 0usize;
        let mut value = counts.entries[index].value;
        while value > 0 {
            digits[used] = cast<u8>(value % 10) + 48;
            used += 1;
            value /= 10;
        }
        while used > 0 {
            used -= 1;
            bytes_push(inout line, digits[used]);
        }
        bytes_push(inout line, 10);
        if !write_all(in line, true) { return false; }
    }
    return true;
}

if arg_count() > 1 {
    complain(in string_from("usage: word-count [FILE]\n"));
    exit(2);
}
let mut input = Input::Stdin;
if arg_count() == 1 {
    let path = arg(0);
    let opened = open_file(in path);
    if !opened.ok {
        complain(in string_from("word-count: cannot open file; check its path and AGENTLANG_FILES_ROOT\n"));
        exit(1);
    }
    input = Input::File(opened.file);
}
let mut scanner = Scanner { counts: textmap::new(), word: string_new(), scalar: 0, minimum: 0, remaining: 0 };
let status = read_input(input, inout scanner);
match input {
    Input::Stdin => {}
    Input::File(file) => { al_files_close(file); }
}
if status == 1 {
    complain(in string_from("word-count: input read failed\n"));
    exit(1);
}
if status == 2 {
    complain(in string_from("word-count: input is not valid UTF-8\n"));
    exit(1);
}
if !print_counts(in scanner.counts) {
    complain(in string_from("word-count: output write failed\n"));
    exit(1);
}
