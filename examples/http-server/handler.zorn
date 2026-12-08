patch http_server base #{{ir_hash}} {
    fn ok_response() -> Bytes {
        return string_to_bytes(in string_from("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nlive\n"));
    }
}
