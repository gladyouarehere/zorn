// Havlak loop recognition, derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// Copyright 2011 Google Inc. Licensed under the Apache License, Version 2.0;
// you may not use this file except in compliance with the License. You may
// obtain a copy at http://www.apache.org/licenses/LICENSE-2.0. Distributed on
// an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND.
// Modified: ported to agentlang from the pinned AWFY Java sources.
//
// Basic blocks and loops own their edge and member vectors, so they live in
// sequences and are referenced by index. Union-find nodes and dictionary
// entries are Copy records linked by generational handles in arenas. Every
// HavlakLoopFinder allocates its sets, vectors, union-find nodes and identity
// dictionary afresh, as the upstream benchmark does on each findLoops call.

/// Marker for unvisited blocks: Java's Integer.MAX_VALUE.
fn unvisited() -> usize { return 2147483647; }
/// Safeguard against pathological algorithm behavior.
fn max_non_back_preds() -> usize { return 32768; }
/// Key used for a null block in the identity dictionary.
fn null_block() -> usize { return 18446744073709551615; }

enum BasicBlockClass {
    BbTop,
    BbNonHeader,
    BbReducible,
    BbSelf,
    BbIrreducible,
    BbDead,
    BbLast,
}

struct BasicBlock {
    in_edges: Seq<usize>,
    out_edges: Seq<usize>,
    name: u32,
}
struct BasicBlockEdge { from: usize, to: usize }

/// basic_block_map is the upstream Vector<BasicBlock> indexed by name; blocks
/// owns the block objects in creation order.
struct ControlFlowGraph {
    basic_block_map: Seq<Option<usize>>,
    blocks: Seq<BasicBlock>,
    start_node: Option<usize>,
    edge_list: Seq<BasicBlockEdge>,
}

struct SimpleLoop {
    basic_blocks: Seq<usize>,
    children: Seq<usize>,
    parent: Option<usize>,
    header: Option<usize>,
    is_reducible: bool,
    is_root: bool,
    counter: usize,
    nesting_level: usize,
    depth_level: usize,
}
struct LoopStructureGraph { root: usize, loops: Seq<SimpleLoop>, loop_counter: usize }

struct UnionFindNode {
    parent: Option<Handle<UnionFindNode>>,
    bb: Option<usize>,
    loop_ref: Option<usize>,
    dfs_number: usize,
}

/// AWFY's chained IdentityDictionary<BasicBlock, Integer>.
struct DictEntry { hash: u32, key: usize, value: usize, next: Option<Handle<DictEntry>> }
struct IdentityDictionary { buckets: Seq<Option<Handle<DictEntry>>>, entries: Arena<DictEntry>, size: usize }

/// Vector<UnionFindNode> with AWFY's constant-time removeFirst.
struct NodeVector { items: Seq<Handle<UnionFindNode>>, first: usize }

struct HavlakLoopFinder {
    non_back_preds: Seq<Seq<usize>>,
    back_preds: Seq<Seq<usize>>,
    number: IdentityDictionary,
    max_size: usize,
    header: Seq<usize>,
    kinds: Seq<BasicBlockClass>,
    last: Seq<usize>,
    nodes: Seq<Handle<UnionFindNode>>,
    union_find: Arena<UnionFindNode>,
}

struct LoopTesterApp { cfg: ControlFlowGraph, lsg: LoopStructureGraph }

/// size is the number of dummy loops (AWFY's inner iterations); the host sets it.
/// checksum packs the loop count above the node count.
struct State { checksum: u64, size: u32 }

cell havlak { state: State; caps: []; }

fn havlak.init() -> State { return State { checksum: 0, size: 1500 }; }

// ---- som.IdentityDictionary -------------------------------------------------

fn block_hash(name: u32) -> u32 { return name ^ (name >> 16); }

fn new_buckets(capacity: usize) -> Seq<Option<Handle<DictEntry>>> {
    let mut buckets: Seq<Option<Handle<DictEntry>>> = seq_new();
    let mut i = 0usize;
    while i < capacity {
        seq_push(inout buckets, None);
        i += 1;
    }
    return move buckets;
}

fn dict_new() -> IdentityDictionary {
    return IdentityDictionary { buckets: new_buckets(16), entries: arena_new(), size: 0 };
}

fn dict_at(in d: IdentityDictionary, key: usize, hash: u32) -> Option<usize> {
    let mut e = seq_get(in d.buckets, (seq_len(in d.buckets) - 1) & cast<usize>(hash));
    while is_some(e) {
        let entry = unwrap(e);
        if d.entries[entry].hash == hash && d.entries[entry].key == key { return Some(d.entries[entry].value); }
        e = d.entries[entry].next;
    }
    return None;
}

fn dict_at_put(inout d: IdentityDictionary, key: usize, hash: u32, value: usize) -> void {
    let i = (seq_len(in d.buckets) - 1) & cast<usize>(hash);
    let current = seq_get(in d.buckets, i);
    if is_none(current) {
        let entry = arena_alloc(inout d.entries, DictEntry { hash: hash, key: key, value: value, next: None });
        d.buckets[i] = Some(entry);
        d.size += 1;
    } else {
        insert_bucket_entry(inout d, key, hash, value, unwrap(current));
    }
    if d.size > seq_len(in d.buckets) { dict_resize(inout d); }
}

fn insert_bucket_entry(inout d: IdentityDictionary, key: usize, hash: u32, value: usize, head: Handle<DictEntry>) -> void {
    let mut current = head;
    while true {
        if d.entries[current].hash == hash && d.entries[current].key == key {
            d.entries[current].value = value;
            return;
        }
        if is_none(d.entries[current].next) {
            d.size += 1;
            let entry = arena_alloc(inout d.entries, DictEntry { hash: hash, key: key, value: value, next: None });
            d.entries[current].next = Some(entry);
            return;
        }
        current = unwrap(d.entries[current].next);
    }
}

fn dict_resize(inout d: IdentityDictionary) -> void {
    let old_length = seq_len(in d.buckets);
    let mut old_storage = new_buckets(old_length * 2);
    swap(inout old_storage, inout d.buckets);
    // transferEntries
    for i in 0..old_length {
        let current = seq_get(in old_storage, i);
        if is_some(current) {
            old_storage[i] = None;
            let head = unwrap(current);
            if is_none(d.entries[head].next) {
                d.buckets[cast<usize>(d.entries[head].hash) & (seq_len(in d.buckets) - 1)] = current;
            } else {
                split_bucket(inout d, old_length, i, head);
            }
        }
    }
}

fn split_bucket(inout d: IdentityDictionary, old_length: usize, i: usize, head: Handle<DictEntry>) -> void {
    let mut lo_head: Option<Handle<DictEntry>> = None;
    let mut lo_tail: Option<Handle<DictEntry>> = None;
    let mut hi_head: Option<Handle<DictEntry>> = None;
    let mut hi_tail: Option<Handle<DictEntry>> = None;
    let mut current: Option<Handle<DictEntry>> = Some(head);
    while is_some(current) {
        let entry = unwrap(current);
        if (cast<usize>(d.entries[entry].hash) & old_length) == 0 {
            match lo_tail {
                None => { lo_head = current; }
                Some(tail) => { d.entries[tail].next = current; }
            }
            lo_tail = current;
        } else {
            match hi_tail {
                None => { hi_head = current; }
                Some(tail) => { d.entries[tail].next = current; }
            }
            hi_tail = current;
        }
        current = d.entries[entry].next;
    }
    match lo_tail {
        Some(tail) => {
            d.entries[tail].next = None;
            d.buckets[i] = lo_head;
        }
        None => {}
    }
    match hi_tail {
        Some(tail) => {
            d.entries[tail].next = None;
            d.buckets[i + old_length] = hi_head;
        }
        None => {}
    }
}

fn dict_remove_all(inout d: IdentityDictionary) -> void {
    let capacity = seq_len(in d.buckets);
    d.buckets = new_buckets(capacity);
    d.entries = arena_new();
    d.size = 0;
}

// ---- som.Set / som.IdentitySet / som.Vector helpers -------------------------

fn set_add(inout items: Seq<usize>, value: usize) -> void {
    for i in 0..seq_len(in items) {
        if seq_get(in items, i) == value { return; }
    }
    seq_push(inout items, value);
}

fn has_node(in items: Seq<Handle<UnionFindNode>>, node: Handle<UnionFindNode>) -> bool {
    for i in 0..seq_len(in items) {
        if seq_get(in items, i) == node { return true; }
    }
    return false;
}

// ---- ControlFlowGraph and BasicBlockEdge ------------------------------------

fn cfg_new() -> ControlFlowGraph {
    return ControlFlowGraph { basic_block_map: seq_new(), blocks: seq_new(), start_node: None, edge_list: seq_new() };
}

fn create_node(inout cfg: ControlFlowGraph, name: u32) -> usize {
    let index = cast<usize>(name);
    let mut node = 0usize;
    let mut existing: Option<usize> = None;
    if index < seq_len(in cfg.basic_block_map) { existing = seq_get(in cfg.basic_block_map, index); }
    match existing {
        Some(found) => { node = found; }
        None => {
            node = seq_len(in cfg.blocks);
            seq_push(inout cfg.blocks, BasicBlock { in_edges: seq_new(), out_edges: seq_new(), name: name });
            // Vector.atPut: grow with null entries up to the index.
            while seq_len(in cfg.basic_block_map) <= index { seq_push(inout cfg.basic_block_map, None); }
            cfg.basic_block_map[index] = Some(node);
        }
    }
    if seq_len(in cfg.basic_block_map) == 1 { cfg.start_node = Some(node); }
    return node;
}

/// new BasicBlockEdge(cfg, from, to)
fn add_edge(inout cfg: ControlFlowGraph, from_name: u32, to_name: u32) -> void {
    let from = create_node(inout cfg, from_name);
    let to = create_node(inout cfg, to_name);
    seq_push(inout cfg.blocks[from].out_edges, to);
    seq_push(inout cfg.blocks[to].in_edges, from);
    seq_push(inout cfg.edge_list, BasicBlockEdge { from: from, to: to });
}

// ---- SimpleLoop and LoopStructureGraph --------------------------------------

fn new_loop(bb: Option<usize>, is_reducible: bool) -> SimpleLoop {
    let mut result = SimpleLoop {
        basic_blocks: seq_new(), children: seq_new(), parent: None, header: bb, is_reducible: is_reducible,
        is_root: false, counter: 0, nesting_level: 0, depth_level: 0,
    };
    match bb {
        Some(block) => { set_add(inout result.basic_blocks, block); }
        None => {}
    }
    return move result;
}

fn set_nesting_level(inout l: SimpleLoop, level: usize) -> void {
    l.nesting_level = level;
    if level == 0 { l.is_root = true; }
}

fn set_parent(inout lsg: LoopStructureGraph, child: usize, parent: usize) -> void {
    lsg.loops[child].parent = Some(parent);
    set_add(inout lsg.loops[parent].children, child);
}

fn lsg_new() -> LoopStructureGraph {
    let mut lsg = LoopStructureGraph { root: 0, loops: seq_new(), loop_counter: 0 };
    let mut root = new_loop(None, true);
    set_nesting_level(inout root, 0);
    root.counter = lsg.loop_counter;
    lsg.loop_counter += 1;
    lsg.root = seq_len(in lsg.loops);
    seq_push(inout lsg.loops, move root);
    return move lsg;
}

fn create_new_loop(inout lsg: LoopStructureGraph, bb: usize, is_reducible: bool) -> usize {
    let mut created = new_loop(Some(bb), is_reducible);
    created.counter = lsg.loop_counter;
    lsg.loop_counter += 1;
    let index = seq_len(in lsg.loops);
    seq_push(inout lsg.loops, move created);
    return index;
}

fn calculate_nesting_level(inout lsg: LoopStructureGraph) -> void {
    // Link up all first-level loops to the artificial root node.
    for i in 0..seq_len(in lsg.loops) {
        if !lsg.loops[i].is_root && is_none(lsg.loops[i].parent) { set_parent(inout lsg, i, lsg.root); }
    }
    calculate_nesting_level_rec(inout lsg, lsg.root, 0);
}

fn calculate_nesting_level_rec(inout lsg: LoopStructureGraph, current: usize, depth: usize) -> void {
    lsg.loops[current].depth_level = depth;
    for i in 0..seq_len(in lsg.loops[current].children) {
        let child = seq_get(in lsg.loops[current].children, i);
        calculate_nesting_level_rec(inout lsg, child, depth + 1);
        let mut level = lsg.loops[current].nesting_level;
        if 1 + lsg.loops[child].nesting_level > level { level = 1 + lsg.loops[child].nesting_level; }
        set_nesting_level(inout lsg.loops[current], level);
    }
}

// ---- UnionFindNode ----------------------------------------------------------

/// findSet with AWFY's path compression: every collected node's parent becomes
/// the parent the start node had when the search began.
fn find_set(inout nodes: Arena<UnionFindNode>, start: Handle<UnionFindNode>) -> Handle<UnionFindNode> {
    let mut node_list: Seq<Handle<UnionFindNode>> = seq_new();
    let mut node = start;
    let mut parent = unwrap(nodes[node].parent);
    while node != parent {
        let grandparent = unwrap(nodes[parent].parent);
        if parent != grandparent { seq_push(inout node_list, node); }
        node = parent;
        parent = grandparent;
    }
    let first = nodes[start].parent;
    for i in 0..seq_len(in node_list) {
        let item = seq_get(in node_list, i);
        nodes[item].parent = first;
    }
    return node;
}

// ---- HavlakLoopFinder -------------------------------------------------------

fn finder_new() -> HavlakLoopFinder {
    return HavlakLoopFinder {
        non_back_preds: seq_new(), back_preds: seq_new(), number: dict_new(), max_size: 0,
        header: seq_new(), kinds: seq_new(), last: seq_new(), nodes: seq_new(), union_find: arena_new(),
    };
}

fn is_ancestor(in f: HavlakLoopFinder, w: usize, v: usize) -> bool {
    return w <= v && v <= seq_get(in f.last, w);
}

fn do_dfs(inout f: HavlakLoopFinder, in cfg: ControlFlowGraph, current_node: usize, current: usize) -> usize {
    let node = seq_get(in f.nodes, current);
    f.union_find[node] = UnionFindNode { parent: Some(node), bb: Some(current_node), loop_ref: None, dfs_number: current };
    dict_at_put(inout f.number, current_node, block_hash(cfg.blocks[current_node].name), current);
    let mut last_id = current;
    for i in 0..seq_len(in cfg.blocks[current_node].out_edges) {
        let target = seq_get(in cfg.blocks[current_node].out_edges, i);
        if unwrap(dict_at(in f.number, target, block_hash(cfg.blocks[target].name))) == unvisited() {
            last_id = do_dfs(inout f, in cfg, target, last_id + 1);
        }
    }
    f.last[current] = last_id;
    return last_id;
}

fn init_all_nodes(inout f: HavlakLoopFinder, in cfg: ControlFlowGraph) -> void {
    for i in 0..seq_len(in cfg.basic_block_map) {
        match seq_get(in cfg.basic_block_map, i) {
            Some(bb) => { dict_at_put(inout f.number, bb, block_hash(cfg.blocks[bb].name), unvisited()); }
            None => { dict_at_put(inout f.number, null_block(), 0, unvisited()); }
        }
    }
    do_dfs(inout f, in cfg, unwrap(cfg.start_node), 0);
}

fn process_edges(inout f: HavlakLoopFinder, in cfg: ControlFlowGraph, node_w: usize, w: usize) -> void {
    if seq_len(in cfg.blocks[node_w].in_edges) > 0 {
        for i in 0..seq_len(in cfg.blocks[node_w].in_edges) {
            let node_v = seq_get(in cfg.blocks[node_w].in_edges, i);
            let v = unwrap(dict_at(in f.number, node_v, block_hash(cfg.blocks[node_v].name)));
            if v != unvisited() {
                if is_ancestor(in f, w, v) {
                    seq_push(inout f.back_preds[w], v);
                } else {
                    set_add(inout f.non_back_preds[w], v);
                }
            }
        }
    }
}

fn identify_edges(inout f: HavlakLoopFinder, in cfg: ControlFlowGraph, size: usize) -> void {
    for w in 0..size {
        f.header[w] = 0;
        f.kinds[w] = BasicBlockClass::BbNonHeader;
        let node = seq_get(in f.nodes, w);
        match f.union_find[node].bb {
            None => { f.kinds[w] = BasicBlockClass::BbDead; }
            Some(node_w) => { process_edges(inout f, in cfg, node_w, w); }
        }
    }
}

fn step_d(inout f: HavlakLoopFinder, w: usize, inout node_pool: Seq<Handle<UnionFindNode>>) -> void {
    for i in 0..seq_len(in f.back_preds[w]) {
        let v = seq_get(in f.back_preds[w], i);
        if v != w {
            let representative = find_set(inout f.union_find, seq_get(in f.nodes, v));
            seq_push(inout node_pool, representative);
        } else {
            f.kinds[w] = BasicBlockClass::BbSelf;
        }
    }
}

fn step_e_process_non_back_preds(inout f: HavlakLoopFinder, w: usize, inout node_pool: Seq<Handle<UnionFindNode>>,
                                 inout work_list: NodeVector, x: Handle<UnionFindNode>) -> void {
    let x_number = f.union_find[x].dfs_number;
    // Vector.forEach rereads the size, so additions during the walk are visited.
    let mut i = 0usize;
    while i < seq_len(in f.non_back_preds[x_number]) {
        let y = seq_get(in f.nodes, seq_get(in f.non_back_preds[x_number], i));
        let ydash = find_set(inout f.union_find, y);
        let ydash_number = f.union_find[ydash].dfs_number;
        if !is_ancestor(in f, w, ydash_number) {
            f.kinds[w] = BasicBlockClass::BbIrreducible;
            set_add(inout f.non_back_preds[w], ydash_number);
        } else if ydash_number != w {
            if !has_node(in node_pool, ydash) {
                seq_push(inout work_list.items, ydash);
                seq_push(inout node_pool, ydash);
            }
        }
        i += 1;
    }
}

fn set_loop_attributes(inout f: HavlakLoopFinder, inout lsg: LoopStructureGraph, w: usize,
                       in node_pool: Seq<Handle<UnionFindNode>>, created: usize) -> void {
    let node_w = seq_get(in f.nodes, w);
    f.union_find[node_w].loop_ref = Some(created);
    for i in 0..seq_len(in node_pool) {
        let node = seq_get(in node_pool, i);
        f.header[f.union_find[node].dfs_number] = w;
        f.union_find[node].parent = Some(node_w);
        // Nested loops are not added, but linked together.
        match f.union_find[node].loop_ref {
            Some(inner) => { set_parent(inout lsg, inner, created); }
            None => { set_add(inout lsg.loops[created].basic_blocks, unwrap(f.union_find[node].bb)); }
        }
    }
}

fn find_loops(inout f: HavlakLoopFinder, in cfg: ControlFlowGraph, inout lsg: LoopStructureGraph) -> void {
    if is_none(cfg.start_node) { return; }
    let size = seq_len(in cfg.basic_block_map);
    f.non_back_preds = seq_new();
    f.back_preds = seq_new();
    dict_remove_all(inout f.number);
    if size > f.max_size {
        f.header = seq_new();
        f.kinds = seq_new();
        f.last = seq_new();
        f.nodes = seq_new();
        for _i in 0..size {
            seq_push(inout f.header, 0);
            seq_push(inout f.kinds, BasicBlockClass::BbTop);
            seq_push(inout f.last, 0);
        }
        f.max_size = size;
    }
    for i in 0..size {
        seq_push(inout f.non_back_preds, seq_new());
        seq_push(inout f.back_preds, seq_new());
        let node = arena_alloc(inout f.union_find, UnionFindNode { parent: None, bb: None, loop_ref: None, dfs_number: 0 });
        if i < seq_len(in f.nodes) { f.nodes[i] = node; } else { seq_push(inout f.nodes, node); }
    }
    init_all_nodes(inout f, in cfg);
    identify_edges(inout f, in cfg, size);
    // Start node is root of all other loops.
    f.header[0] = 0;
    // Step c: visit nodes in reverse DFS preorder, so inner loop headers come first.
    let mut w = size;
    while w > 0 {
        w -= 1;
        // this is 'P' in Havlak's paper
        let mut node_pool: Seq<Handle<UnionFindNode>> = seq_new();
        let node = seq_get(in f.nodes, w);
        match f.union_find[node].bb {
            None => {}
            Some(node_w) => {
                step_d(inout f, w, inout node_pool);
                let mut work_list = NodeVector { items: seq_new(), first: 0 };
                for i in 0..seq_len(in node_pool) { seq_push(inout work_list.items, seq_get(in node_pool, i)); }
                if seq_len(in node_pool) != 0 { f.kinds[w] = BasicBlockClass::BbReducible; }
                while work_list.first < seq_len(in work_list.items) {
                    let x = seq_get(in work_list.items, work_list.first);
                    work_list.first += 1;
                    // Step e: an entry that avoids w makes it an irreducible loop header.
                    if seq_len(in f.non_back_preds[f.union_find[x].dfs_number]) > max_non_back_preds() { return; }
                    step_e_process_non_back_preds(inout f, w, inout node_pool, inout work_list, x);
                }
                // Collapse the SCC into one node and link in a loop descriptor.
                if seq_len(in node_pool) > 0 || seq_get(in f.kinds, w) == BasicBlockClass::BbSelf {
                    let created = create_new_loop(inout lsg, node_w, seq_get(in f.kinds, w) != BasicBlockClass::BbIrreducible);
                    set_loop_attributes(inout f, inout lsg, w, in node_pool, created);
                }
            }
        }
    }
}

// ---- LoopTesterApp ----------------------------------------------------------

fn app_new() -> LoopTesterApp {
    let mut app = LoopTesterApp { cfg: cfg_new(), lsg: lsg_new() };
    create_node(inout app.cfg, 0);
    return move app;
}

/// Four blocks forming an if/then/else diamond.
fn build_diamond(inout cfg: ControlFlowGraph, start: u32) -> u32 {
    let bb0 = start;
    add_edge(inout cfg, bb0, bb0 + 1);
    add_edge(inout cfg, bb0, bb0 + 2);
    add_edge(inout cfg, bb0 + 1, bb0 + 3);
    add_edge(inout cfg, bb0 + 2, bb0 + 3);
    return bb0 + 3;
}

fn build_connect(inout cfg: ControlFlowGraph, start: u32, end: u32) -> void { add_edge(inout cfg, start, end); }

fn build_straight(inout cfg: ControlFlowGraph, start: u32, n: u32) -> u32 {
    for i in 0..n { build_connect(inout cfg, start + i, start + i + 1); }
    return start + n;
}

/// A simple loop with two diamonds in it.
fn build_base_loop(inout cfg: ControlFlowGraph, from: u32) -> u32 {
    let header = build_straight(inout cfg, from, 1);
    let diamond1 = build_diamond(inout cfg, header);
    let d11 = build_straight(inout cfg, diamond1, 1);
    let diamond2 = build_diamond(inout cfg, d11);
    let mut footer = build_straight(inout cfg, diamond2, 1);
    build_connect(inout cfg, diamond2, d11);
    build_connect(inout cfg, diamond1, header);
    build_connect(inout cfg, footer, from);
    footer = build_straight(inout cfg, footer, 1);
    return footer;
}

fn construct_simple_cfg(inout cfg: ControlFlowGraph) -> void {
    create_node(inout cfg, 0);
    build_base_loop(inout cfg, 0);
    create_node(inout cfg, 1);
    add_edge(inout cfg, 0, 2);
}

fn construct_cfg(inout cfg: ControlFlowGraph, par_loops: u32, ppar_loops: u32, pppar_loops: u32) -> void {
    let mut n = 2u32;
    for _parlooptrees in 0..par_loops {
        create_node(inout cfg, n + 1);
        build_connect(inout cfg, 2, n + 1);
        n += 1;
        for _i in 0..ppar_loops {
            let top = n;
            n = build_straight(inout cfg, n, 1);
            for _j in 0..pppar_loops { n = build_base_loop(inout cfg, n); }
            let bottom = build_straight(inout cfg, n, 1);
            build_connect(inout cfg, n, top);
            n = bottom;
        }
        build_connect(inout cfg, n, 1);
    }
}

fn find_loops_in(in cfg: ControlFlowGraph, inout lsg: LoopStructureGraph) -> void {
    let mut finder = finder_new();
    find_loops(inout finder, in cfg, inout lsg);
}

/// Returns the loop count times 2^32 plus the node count.
fn app_main(inout app: LoopTesterApp, num_dummy_loops: u32, find_loop_iterations: u32,
            par_loops: u32, ppar_loops: u32, pppar_loops: u32) -> u64 {
    construct_simple_cfg(inout app.cfg);
    for _dummyloop in 0..num_dummy_loops { find_loops_in(in app.cfg, inout app.lsg); }
    construct_cfg(inout app.cfg, par_loops, ppar_loops, pppar_loops);
    // Loop recognition once, then findLoopIterations more times on fresh graphs.
    find_loops_in(in app.cfg, inout app.lsg);
    for _i in 0..find_loop_iterations {
        let mut lsg = lsg_new();
        find_loops_in(in app.cfg, inout lsg);
    }
    calculate_nesting_level(inout app.lsg);
    return cast<u64>(seq_len(in app.lsg.loops)) * 4294967296u64 + cast<u64>(seq_len(in app.cfg.basic_block_map));
}

fn havlak.step(inout state: State, _dt: f64) -> void {
    let mut app = app_new();
    state.checksum = app_main(inout app, state.size, 50, 10, 10, 5);
}
