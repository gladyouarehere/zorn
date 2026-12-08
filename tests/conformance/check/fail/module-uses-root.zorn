//! expect: E_PRIVATE_ITEM @ 5:12

pub fn text::count(spaces: u64) -> u64 {
    // A module cannot depend on the program that imports it.
    return helper(spaces);
}

fn helper(spaces: u64) -> u64 {
    return spaces;
}

println("x");
