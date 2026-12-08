import ops;

if arg_count() != 1 {
    exit(64);
}
let word = arg(0);
match ops::dispatch(in word) {
    Some(status) => { exit(status); },
    None => { exit(64); },
}
