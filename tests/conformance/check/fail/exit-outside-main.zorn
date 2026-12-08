//! expect: E_EXIT_OUTSIDE_MAIN @ 5:5
// Only the main block ends the program; a function returns a status instead (§10.6.5).
fn fail(code: u8) -> void {
    assert code > 0u8;
    exit(code);
}

fail(1u8);
