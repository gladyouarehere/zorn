import http;

// Feed each byte separately, including the CRLF boundaries.
let mut request = http::new();
let input = string_to_bytes(in string_from("GET /abc HTTP/1.1\r\nHost: example\r\n\r\n"));
for i in 0..bytes_len(in input) {
    bytes_set(inout request.data, request.used, bytes_get(in input, i));
    let result = http::consume(inout request, 1);
    if i + 1 == bytes_len(in input) {
        assert result == http::Parse::Ready;
    } else {
        assert result == http::Parse::More;
    }
}
assert request.is_get;
assert request.target_start == 4;
assert request.target_end == 8;

// A second request in the same read is never accepted as part of the first.
let mut pipelined = http::new();
let extra = string_to_bytes(in string_from("GET / HTTP/1.1\r\nHost: example\r\n\r\nGET / HTTP/1.0\r\n\r\n"));
for i in 0..bytes_len(in extra) {
    bytes_set(inout pipelined.data, i, bytes_get(in extra, i));
}
assert http::consume(inout pipelined, bytes_len(in extra)) == http::Parse::Invalid;
