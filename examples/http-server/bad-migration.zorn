patch http_server base #{{ir_hash}} {
    fn ok_response() -> Bytes {
        return string_to_bytes(in string_from("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbad\n"));
    }

    migrate Server#{{type_hash:Server}} -> Server (old) {
        assert old.requests == 0;
        return Server { requests: 0, ..old };
    }
}
