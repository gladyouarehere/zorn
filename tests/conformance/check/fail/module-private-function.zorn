//! expect: E_PRIVATE_ITEM @ 9:12

fn text::helper(spaces: u64) -> u64 {
    return spaces + 1;
}

fn words(spaces: u64) -> u64 {
    // The root cannot call a module's private declaration.
    return text::helper(spaces);
}

println("x");
