pub struct Entry {
    key: String,
    value: Element,
}

pub struct Map {
    entries: Seq<Entry>,
    // The low 32 bits hold a one-based entry index, 0 for empty, or 0xffffffff
    // for a tombstone. Bucket zero's high bits count tombstones. Older maps
    // have zero high bits and no tombstones.
    buckets: Seq<usize>,
}

struct Probe {
    slot: usize,
    entry: usize,
}

pub fn new() -> Map {
    return Map { entries: seq_new(), buckets: seq_new() };
}

pub fn len(in map: Map) -> usize {
    return seq_len(in map.entries);
}

fn hash(in key: String) -> u64 {
    let mut result = 14695981039346656037u64;
    for i in 0..string_len(in key) {
        result = wrapping_mul(result ^ cast<u64>(string_byte(in key, i)), 1099511628211u64);
    }
    return result;
}

fn empty_slot(in buckets: Seq<usize>, in key: String) -> usize {
    let count = seq_len(in buckets);
    let mut slot = cast<usize>(hash(in key) % cast<u64>(count));
    while buckets[slot] != 0 {
        slot = (slot + 1) % count;
    }
    return slot;
}

fn find_slot(in map: Map, in key: String) -> Probe {
    let count = seq_len(in map.buckets);
    let mut first_deleted = count;
    let mut slot = cast<usize>(hash(in key) % cast<u64>(count));
    let mut entry = map.buckets[slot] & 0xffffffff;
    while entry != 0 {
        if entry == 0xffffffff {
            if first_deleted == count {
                first_deleted = slot;
            }
        } else if string_eq(in map.entries[entry - 1].key, in key) {
            return Probe { slot: slot, entry: entry };
        }
        slot = (slot + 1) % count;
        entry = map.buckets[slot] & 0xffffffff;
    }
    if first_deleted != count {
        return Probe { slot: first_deleted, entry: 0xffffffff };
    }
    return Probe { slot: slot, entry: 0 };
}

pub fn index(in map: Map, in key: String) -> Option<usize> {
    if seq_len(in map.buckets) == 0 {
        return None;
    }
    let probe = find_slot(in map, in key);
    if probe.entry == 0 || probe.entry == 0xffffffff {
        return None;
    }
    return Some(probe.entry - 1);
}

pub fn same_keys(in a: Map, in b: Map) -> bool {
    if len(in a) != len(in b) {
        return false;
    }
    for i in 0..len(in a) {
        if is_none(index(in b, in a.entries[i].key)) {
            return false;
        }
    }
    return true;
}

pub fn insert(inout map: Map, move entry: Entry) -> bool {
    let count = seq_len(in map.buckets);
    let next_index = len(in map) + 1;
    let mut capacity = 16usize;
    if count != 0 {
        let probe = find_slot(in map, in entry.key);
        let reuse = probe.entry == 0xffffffff;
        if probe.entry != 0 && !reuse {
            let i = probe.entry - 1;
            swap(inout map.entries[i], inout entry);
            return false;
        }
        let tombstones = map.buckets[0] >> 32;
        // Leave at least a quarter of the buckets empty. After a rebuild at
        // this capacity, at least a quarter of the table can be used again.
        if next_index > count / 2 {
            capacity = count * 2;
        } else if reuse || next_index + tombstones <= count - count / 4 {
            seq_push(inout map.entries, move entry);
            map.buckets[probe.slot] = (map.buckets[probe.slot] & 0xffffffff00000000) | next_index;
            if reuse {
                map.buckets[0] -= 1usize << 32;
            }
            return true;
        } else {
            capacity = count;
        }
    }

    let mut next: Seq<usize> = seq_new();
    for _slot in 0..capacity {
        seq_push(inout next, 0);
    }
    for i in 0..len(in map) {
        let slot = empty_slot(in next, in map.entries[i].key);
        next[slot] = i + 1;
    }
    let slot = empty_slot(in next, in entry.key);
    next[slot] = next_index;
    seq_push(inout map.entries, move entry);
    map.buckets = move next;
    return true;
}

/// Removes a key and fills its entry position with the previous last entry.
/// A later insertion of the removed key appends it to the entries.
pub fn remove(inout map: Map, in key: String) -> bool {
    if seq_len(in map.buckets) == 0 {
        return false;
    }
    let probe = find_slot(in map, in key);
    if probe.entry == 0 || probe.entry == 0xffffffff {
        return false;
    }
    let removed_index = probe.entry - 1;
    let last = len(in map) - 1;
    let mut moved_slot = probe.slot;
    if removed_index != last {
        let moved = find_slot(in map, in map.entries[last].key);
        moved_slot = moved.slot;
    }

    // Keep ownership of the removed entry until all bucket writes finish.
    // Destruction of an owned element can poll for interruption.
    let mut removed = seq_remove(inout map.entries, last);
    if removed_index != last {
        swap(inout map.entries[removed_index], inout removed);
        map.buckets[moved_slot] = (map.buckets[moved_slot] & 0xffffffff00000000) | probe.entry;
    }
    if last == 0 {
        map.buckets = seq_new();
    } else {
        map.buckets[probe.slot] |= 0xffffffff;
        map.buckets[0] += 1usize << 32;
    }
    return true;
}
