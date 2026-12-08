import textset_storage;

pub struct Set {
    storage: textset_storage::Map,
}

pub fn new() -> Set {
    return Set { storage: textset_storage::new() };
}

pub fn len(in set: Set) -> usize {
    return textset_storage::len(in set.storage);
}

pub fn contains(in set: Set, in key: String) -> bool {
    return is_some(textset_storage::index(in set.storage, in key));
}

pub fn insert(inout set: Set, move key: String) -> bool {
    return textset_storage::insert(inout set.storage, textset_storage::Entry { key: move key, value: 0 });
}

pub fn remove(inout set: Set, in key: String) -> bool {
    return textset_storage::remove(inout set.storage, in key);
}

pub fn equal(in a: Set, in b: Set) -> bool {
    return textset_storage::same_keys(in a.storage, in b.storage);
}
