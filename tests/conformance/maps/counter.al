import textmap;
import textset;
import textvalues;

struct State {
    counts: textmap::Map,
    mirror: textmap::Map,
    names: textset::Set,
    shadow: textset::Set,
    texts: textvalues::Map,
    stage: u8,
}

cell census { state: State; }

fn record(inout state: State, in word: String) -> void {
    let found = textmap::index(in state.counts, in word);
    match found {
        Some(i) => { state.counts.entries[i].value += 1; }
        None => {
            let key = string_slice(in word, 0, string_len(in word));
            textmap::insert(inout state.counts, textmap::Entry { key: move key, value: 1 });
            let name = string_slice(in word, 0, string_len(in word));
            textset::insert(inout state.names, move name);
        }
    }
}

fn equal_counts(in a: textmap::Map, in b: textmap::Map) -> bool {
    if !textmap::same_keys(in a, in b) { return false; }
    for i in 0..textmap::len(in a) {
        let index = unwrap(textmap::index(in b, in a.entries[i].key));
        if a.entries[i].value != b.entries[index].value { return false; }
    }
    return true;
}

fn valid(in map: textmap::Map) -> bool {
    for i in 0..textmap::len(in map) {
        let found = textmap::index(in map, in map.entries[i].key);
        if is_none(found) || unwrap(found) != i { return false; }
    }
    return true;
}

fn check_deletion() -> void {
    let mut map = textmap::new();
    assert !textmap::remove(inout map, in string_from("p"));
    // The FNV-1a home for p, 0, P and @ is 15. The cluster wraps across
    // bucket zero, which is also the home for %.
    assert textmap::insert(inout map, textmap::Entry { key: string_from("p"), value: 1 });
    assert textmap::insert(inout map, textmap::Entry { key: string_from("%"), value: 2 });
    assert textmap::insert(inout map, textmap::Entry { key: string_from("0"), value: 3 });
    assert textmap::insert(inout map, textmap::Entry { key: string_from("P"), value: 4 });
    assert map.buckets[15] == 1 && map.buckets[0] == 2 && map.buckets[1] == 3 && map.buckets[2] == 4;
    assert !textmap::remove(inout map, in string_from("@"));
    assert textmap::remove(inout map, in string_from("%"));
    assert unwrap(textmap::index(in map, in string_from("P"))) == 1;
    assert is_none(textmap::index(in map, in string_from("%")));
    assert !textmap::insert(inout map, textmap::Entry { key: string_from("0"), value: 30 });
    assert textmap::remove(inout map, in string_from("p"));
    assert unwrap(textmap::index(in map, in string_from("0"))) == 0;
    assert map.entries[0].value == 30;
    assert textmap::insert(inout map, textmap::Entry { key: string_from("@"), value: 5 });
    assert textmap::remove(inout map, in string_from("P"));
    assert textmap::insert(inout map, textmap::Entry { key: string_from("%"), value: 20 });
    assert unwrap(textmap::index(in map, in string_from("%"))) == 2;
    assert valid(in map);
    assert textmap::remove(inout map, in string_from("%"));
    assert textmap::remove(inout map, in string_from("@"));
    assert textmap::remove(inout map, in string_from("0"));
    assert textmap::len(in map) == 0;
    assert is_none(textmap::index(in map, in string_from("0")));

    // With p still live, use each of buckets 0 through 11 in turn.
    // The last insertion must clear tombstones at the existing capacity.
    assert textmap::insert(inout map, textmap::Entry { key: string_from("p"), value: 1 });
    let keys = string_from("%.#$)\"'(-&+,");
    for i in 0..string_len(in keys) {
        let key = string_slice(in keys, i, i + 1);
        assert textmap::insert(inout map, textmap::Entry {
            key: string_slice(in key, 0, 1), value: 2,
        });
        assert textmap::remove(inout map, in key);
        assert is_none(textmap::index(in map, in key));
    }
    assert seq_len(in map.buckets) == 16;
    assert map.buckets[0] >> 32 == 1;
    assert unwrap(textmap::index(in map, in string_from("p"))) == 0;
}

fn census.init() -> State {
    return State {
        counts: textmap::new(), mirror: textmap::new(),
        names: textset::new(), shadow: textset::new(),
        texts: textvalues::new(), stage: 0,
    };
}

fn census.step(inout s: State, dt: f64) -> void {
    if s.stage != 0 {
        for i in 0u32..4096u32 {
            let mut word = string_from("pressure-");
            string_push_char(inout word, i + 33);
            textmap::insert(inout s.counts, textmap::Entry { key: move word, value: 1 });
        }
        return;
    }

    check_deletion();

    let input = string_from("a q a café q café b c d e f g h i j k l m n o p r s t u");
    let mut start = 0usize;
    let end = string_len(in input);
    for i in 0..end {
        if string_byte(in input, i) == 32 {
            record(inout s, in string_slice(in input, start, i));
            start = i + 1;
        }
    }
    record(inout s, in string_slice(in input, start, end));
    record(inout s, in string_from(""));
    record(inout s, in string_from("\0"));
    assert !textset::insert(inout s.names, string_from("a"));

    let total = textmap::len(in s.counts);
    for i in 0..total {
        let j = total - i - 1;
        let key = string_slice(in s.counts.entries[j].key, 0, string_len(in s.counts.entries[j].key));
        let value = s.counts.entries[j].value;
        textmap::insert(inout s.mirror, textmap::Entry { key: move key, value: value });
        let name = string_slice(in s.counts.entries[j].key, 0, string_len(in s.counts.entries[j].key));
        textset::insert(inout s.shadow, move name);
        let textkey = string_slice(in s.counts.entries[j].key, 0, string_len(in s.counts.entries[j].key));
        let textvalue = string_slice(in s.counts.entries[j].key, 0, string_len(in s.counts.entries[j].key));
        textvalues::insert(inout s.texts, textvalues::Entry { key: move textkey, value: move textvalue });
    }
    assert !textvalues::insert(inout s.texts, textvalues::Entry { key: string_from("a"), value: string_from("changed") });
    let text_index = unwrap(textvalues::index(in s.texts, in string_from("a")));
    assert string_eq(in s.texts.entries[text_index].value, in string_from("changed"));
    let removed = unwrap(textvalues::index(in s.texts, in string_from("q")));
    assert textvalues::remove(inout s.texts, in string_from("q"));
    let moved = unwrap(textvalues::index(in s.texts, in string_from("a")));
    assert moved == removed && string_eq(in s.texts.entries[moved].value, in string_from("changed"));
    assert textvalues::insert(inout s.texts, textvalues::Entry { key: string_from("q"), value: string_from("q") });
    assert equal_counts(in s.counts, in s.mirror);
    assert textset::equal(in s.names, in s.shadow);
    s.stage = 1;
}

fn census.equal(in s: State) -> bool {
    return equal_counts(in s.counts, in s.mirror) && textset::equal(in s.names, in s.shadow);
}

fn census.valid(in s: State) -> bool {
    return valid(in s.counts);
}

fn census.remove_q(inout s: State) -> bool {
    let removed = textmap::remove(inout s.counts, in string_from("q"));
    let removed_name = textset::remove(inout s.names, in string_from("q"));
    return removed && removed_name;
}

fn census.reinsert_q(inout s: State) -> bool {
    let added = textmap::insert(inout s.counts, textmap::Entry { key: string_from("q"), value: 2 });
    let added_name = textset::insert(inout s.names, string_from("q"));
    return added && added_name;
}

fn census.equal_keys(in s: State) -> bool {
    return textmap::same_keys(in s.counts, in s.mirror);
}

fn census.equal_names(in s: State) -> bool {
    return textset::equal(in s.names, in s.shadow);
}

fn census.set_a(inout s: State, value: u64) -> void {
    let index = unwrap(textmap::index(in s.counts, in string_from("a")));
    s.counts.entries[index].value = value;
}

fn census.add_other(inout s: State) -> bool {
    let added = textmap::insert(inout s.counts, textmap::Entry { key: string_from("other"), value: 2 });
    let added_name = textset::insert(inout s.names, string_from("other"));
    return added && added_name;
}

fn census.remove_other(inout s: State) -> bool {
    let removed = textmap::remove(inout s.counts, in string_from("other"));
    let removed_name = textset::remove(inout s.names, in string_from("other"));
    return removed && removed_name;
}

fn census.membership(in s: State) -> bool {
    return textset::len(in s.names) == textmap::len(in s.counts)
        && textset::contains(in s.names, in string_from("a"))
        && textset::contains(in s.names, in string_from("q"))
        && !textset::contains(in s.names, in string_from("absent"));
}

fn churn_key(i: u32) -> String {
    let mut key = string_new();
    string_push_char(inout key, 0x1000 + i);
    return move key;
}

fn census.churn(in _state: State, count: u32) -> bool {
    let mut map = textmap::new();
    for i in 0..count {
        assert textmap::insert(inout map, textmap::Entry { key: churn_key(i), value: cast<u64>(i) });
    }
    for i in 0..count {
        let key = churn_key(i);
        let pos = unwrap(textmap::index(in map, in key));
        assert map.entries[pos].value == cast<u64>(i);
        assert textmap::remove(inout map, in key);
        assert is_none(textmap::index(in map, in key));
        assert textmap::insert(inout map, textmap::Entry { key: move key, value: cast<u64>(i) + 1 });
    }
    assert textmap::len(in map) == cast<usize>(count);
    assert valid(in map);
    for i in 0..count {
        let key = churn_key(i);
        let pos = unwrap(textmap::index(in map, in key));
        assert map.entries[pos].value == cast<u64>(i) + 1;
        assert textmap::remove(inout map, in key);
    }
    return textmap::len(in map) == 0;
}
