#define FILES_DIR "Handle<FileDir>"
#define FILES_FILE "Handle<File>"
#define FILES_IMPORT(name, sig, params, ret, doc) \
    {"zorn_files_" #name, "fn zorn_files_" #name sig " caps [files] -> " ret, "files", \
     (zorn_fnptr_t)zorn_files_##name, doc, params, ret, true}

    FILES_IMPORT(root, "()", NULL, FILES_DIR, "Open the granted root directory."),
    FILES_IMPORT(dir_open, "(" FILES_DIR ", in Bytes)", PARAMS({"value", FILES_DIR}, {"in", "Bytes"}),
                 FILES_DIR, "Open a directory beneath a directory handle."),
    FILES_IMPORT(open, "(" FILES_DIR ", in Bytes, u32)",
                 PARAMS({"value", FILES_DIR}, {"in", "Bytes"}, {"value", "u32"}),
                 FILES_FILE, "Open a regular file beneath a directory handle."),
    FILES_IMPORT(open_error, "(" FILES_DIR ")", PARAMS({"value", FILES_DIR}),
                 "i64", "Return the last open result, or a negative errno."),
    FILES_IMPORT(next, "(" FILES_DIR ", inout Bytes, usize)",
                 PARAMS({"value", FILES_DIR}, {"inout", "Bytes"}, {"value", "usize"}),
                 "i64", "Read one directory entry name, or return a negative errno."),
    FILES_IMPORT(read, "(" FILES_FILE ", inout Bytes, usize, usize)",
                 PARAMS({"value", FILES_FILE}, {"inout", "Bytes"}, {"value", "usize"}, {"value", "usize"}),
                 "i64", "Read a bounded range of file bytes."),
    FILES_IMPORT(write, "(" FILES_FILE ", in Bytes, usize, usize)",
                 PARAMS({"value", FILES_FILE}, {"in", "Bytes"}, {"value", "usize"}, {"value", "usize"}),
                 "i64", "Write a bounded range of file bytes."),
    FILES_IMPORT(sync, "(" FILES_FILE ", bool)",
                 PARAMS({"value", FILES_FILE}, {"value", "bool"}),
                 "i64", "Synchronize file data or data and metadata."),
    FILES_IMPORT(rename, "(" FILES_DIR ", in Bytes, " FILES_DIR ", in Bytes)",
                 PARAMS({"value", FILES_DIR}, {"in", "Bytes"}, {"value", FILES_DIR}, {"in", "Bytes"}),
                 "i64", "Rename an entry without replacing an existing entry."),
    FILES_IMPORT(unlink, "(" FILES_DIR ", in Bytes)", PARAMS({"value", FILES_DIR}, {"in", "Bytes"}),
                 "i64", "Remove a file or symbolic link."),
    FILES_IMPORT(close, "(" FILES_FILE ")", PARAMS({"value", FILES_FILE}),
                 "bool", "Close a file; return false if the handle is stale."),
    FILES_IMPORT(dir_close, "(" FILES_DIR ")", PARAMS({"value", FILES_DIR}),
                 "bool", "Close a directory; return false if the handle is stale."),

#undef FILES_IMPORT
#undef FILES_FILE
#undef FILES_DIR
