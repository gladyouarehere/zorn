// Havlak loop recognition, derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// Copyright 2011 Google Inc. Licensed under the Apache License, Version 2.0;
// you may not use this file except in compliance with the License. You may
// obtain a copy at http://www.apache.org/licenses/LICENSE-2.0. Distributed on
// an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND.
// Modified: ported to Rust from the pinned AWFY Java sources.
//
// Index-based port, following bench/cross-language/havlak.al: basic blocks
// live in the CFG's Vec and are referenced by index, loops live in the LSG's
// Vec, and union-find nodes and identity-dictionary entries live in per-finder
// Vecs linked by index. Every findLoops call builds a fresh HavlakLoopFinder
// with fresh sets, vectors, union-find nodes and dictionary, as upstream does.
//
// Usage: havlak INNER WARMUP SAMPLES
// Prints one JSON line with the packed results, per-sample nanoseconds and
// per-sample allocator counters.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

// ---- Allocation counters ------------------------------------------------------

static ALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static REALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static DEALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static REQUESTED_BYTES: AtomicU64 = AtomicU64::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        REQUESTED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        REQUESTED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        REQUESTED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        DEALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[derive(Clone, Copy)]
struct Counters {
    alloc_calls: u64,
    realloc_calls: u64,
    dealloc_calls: u64,
    requested_bytes: u64,
}

impl Counters {
    fn read() -> Counters {
        Counters {
            alloc_calls: ALLOC_CALLS.load(Ordering::Relaxed),
            realloc_calls: REALLOC_CALLS.load(Ordering::Relaxed),
            dealloc_calls: DEALLOC_CALLS.load(Ordering::Relaxed),
            requested_bytes: REQUESTED_BYTES.load(Ordering::Relaxed),
        }
    }

    fn since(self, before: Counters) -> Counters {
        Counters {
            alloc_calls: self.alloc_calls - before.alloc_calls,
            realloc_calls: self.realloc_calls - before.realloc_calls,
            dealloc_calls: self.dealloc_calls - before.dealloc_calls,
            requested_bytes: self.requested_bytes - before.requested_bytes,
        }
    }
}

// ---- Constants ----------------------------------------------------------------

/// Marker for unvisited blocks: Java's Integer.MAX_VALUE.
const UNVISITED: usize = 2147483647;
/// Safeguard against pathological algorithm behavior.
const MAX_NON_BACK_PREDS: usize = 32 * 1024;
/// Key used for a null block in the identity dictionary (hash 0).
const NULL_BLOCK: usize = usize::MAX;
/// Null link for dictionary chains, buckets and uninitialized union-find parents.
const NIL: usize = usize::MAX;

/// Upstream's BB_LAST sentinel is never constructed and is omitted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BasicBlockClass {
    BbTop,
    BbNonHeader,
    BbReducible,
    BbSelf,
    BbIrreducible,
    BbDead,
}

// ---- som.IdentityDictionary<BasicBlock, Integer> ------------------------------

fn block_hash(name: u32) -> u32 {
    name ^ (name >> 16)
}

struct DictEntry {
    hash: u32,
    key: usize,
    value: usize,
    next: usize,
}

struct IdentityDictionary {
    buckets: Vec<usize>,
    entries: Vec<DictEntry>,
    size: usize,
}

const INITIAL_CAPACITY: usize = 16;

impl IdentityDictionary {
    fn new() -> IdentityDictionary {
        IdentityDictionary { buckets: vec![NIL; INITIAL_CAPACITY], entries: Vec::new(), size: 0 }
    }

    fn bucket_idx(&self, hash: u32) -> usize {
        (self.buckets.len() - 1) & hash as usize
    }

    fn new_entry(&mut self, key: usize, value: usize, hash: u32) -> usize {
        let index = self.entries.len();
        self.entries.push(DictEntry { hash, key, value, next: NIL });
        index
    }

    fn at(&self, key: usize, hash: u32) -> Option<usize> {
        let mut e = self.buckets[self.bucket_idx(hash)];
        while e != NIL {
            let entry = &self.entries[e];
            if entry.hash == hash && entry.key == key {
                return Some(entry.value);
            }
            e = entry.next;
        }
        None
    }

    fn at_put(&mut self, key: usize, hash: u32, value: usize) {
        let i = self.bucket_idx(hash);
        let current = self.buckets[i];
        if current == NIL {
            let entry = self.new_entry(key, value, hash);
            self.buckets[i] = entry;
            self.size += 1;
        } else {
            self.insert_bucket_entry(key, value, hash, current);
        }
        if self.size > self.buckets.len() {
            self.resize();
        }
    }

    fn insert_bucket_entry(&mut self, key: usize, value: usize, hash: u32, head: usize) {
        let mut current = head;
        loop {
            if self.entries[current].hash == hash && self.entries[current].key == key {
                self.entries[current].value = value;
                return;
            }
            if self.entries[current].next == NIL {
                self.size += 1;
                let entry = self.new_entry(key, value, hash);
                self.entries[current].next = entry;
                return;
            }
            current = self.entries[current].next;
        }
    }

    fn resize(&mut self) {
        let new_storage = vec![NIL; self.buckets.len() * 2];
        let mut old_storage = std::mem::replace(&mut self.buckets, new_storage);
        self.transfer_entries(&mut old_storage);
    }

    fn transfer_entries(&mut self, old_storage: &mut [usize]) {
        for i in 0..old_storage.len() {
            let current = old_storage[i];
            if current != NIL {
                old_storage[i] = NIL;
                if self.entries[current].next == NIL {
                    let idx = self.entries[current].hash as usize & (self.buckets.len() - 1);
                    self.buckets[idx] = current;
                } else {
                    self.split_bucket(old_storage.len(), i, current);
                }
            }
        }
    }

    fn split_bucket(&mut self, old_length: usize, i: usize, head: usize) {
        let mut lo_head = NIL;
        let mut lo_tail = NIL;
        let mut hi_head = NIL;
        let mut hi_tail = NIL;
        let mut current = head;
        while current != NIL {
            if (self.entries[current].hash as usize & old_length) == 0 {
                if lo_tail == NIL {
                    lo_head = current;
                } else {
                    self.entries[lo_tail].next = current;
                }
                lo_tail = current;
            } else {
                if hi_tail == NIL {
                    hi_head = current;
                } else {
                    self.entries[hi_tail].next = current;
                }
                hi_tail = current;
            }
            current = self.entries[current].next;
        }
        if lo_tail != NIL {
            self.entries[lo_tail].next = NIL;
            self.buckets[i] = lo_head;
        }
        if hi_tail != NIL {
            self.entries[hi_tail].next = NIL;
            self.buckets[i + old_length] = hi_head;
        }
    }

    fn remove_all(&mut self) {
        self.buckets = vec![NIL; self.buckets.len()];
        self.entries = Vec::new();
        self.size = 0;
    }
}

// ---- som.Set / som.IdentitySet --------------------------------------------------

/// Set.add / IdentitySet.add: a linear contains check before the append.
fn set_add(items: &mut Vec<usize>, value: usize) {
    for &item in items.iter() {
        if item == value {
            return;
        }
    }
    items.push(value);
}

// ---- BasicBlock, BasicBlockEdge, ControlFlowGraph -------------------------------

struct BasicBlock {
    in_edges: Vec<usize>,
    out_edges: Vec<usize>,
    name: u32,
}

struct BasicBlockEdge {
    #[allow(dead_code)] // upstream keeps the edge's endpoints but never reads them
    from: usize,
    #[allow(dead_code)]
    to: usize,
}

/// basic_block_map is upstream's Vector<BasicBlock> indexed by name, with null
/// holes; blocks owns the block objects in creation order.
struct ControlFlowGraph {
    basic_block_map: Vec<Option<usize>>,
    blocks: Vec<BasicBlock>,
    start_node: Option<usize>,
    edge_list: Vec<BasicBlockEdge>,
}

impl ControlFlowGraph {
    fn new() -> ControlFlowGraph {
        ControlFlowGraph { basic_block_map: Vec::new(), blocks: Vec::new(), start_node: None, edge_list: Vec::new() }
    }

    fn create_node(&mut self, name: u32) -> usize {
        let index = name as usize;
        let existing = if index < self.basic_block_map.len() { self.basic_block_map[index] } else { None };
        let node = match existing {
            Some(found) => found,
            None => {
                let node = self.blocks.len();
                self.blocks.push(BasicBlock { in_edges: Vec::new(), out_edges: Vec::new(), name });
                // Vector.atPut: grow with null entries up to the index.
                if self.basic_block_map.len() <= index {
                    self.basic_block_map.resize(index + 1, None);
                }
                self.basic_block_map[index] = Some(node);
                node
            }
        };
        if self.num_nodes() == 1 {
            self.start_node = Some(node);
        }
        node
    }

    /// new BasicBlockEdge(cfg, fromName, toName)
    fn new_edge(&mut self, from_name: u32, to_name: u32) {
        let from = self.create_node(from_name);
        let to = self.create_node(to_name);
        self.blocks[from].out_edges.push(to);
        self.blocks[to].in_edges.push(from);
        self.edge_list.push(BasicBlockEdge { from, to });
    }

    fn num_nodes(&self) -> usize {
        self.basic_block_map.len()
    }

    fn hash_of(&self, block: usize) -> u32 {
        block_hash(self.blocks[block].name)
    }
}

// ---- SimpleLoop and LoopStructureGraph -----------------------------------------

struct SimpleLoop {
    basic_blocks: Vec<usize>,
    children: Vec<usize>,
    parent: Option<usize>,
    #[allow(dead_code)] // @SuppressWarnings("unused") upstream
    header: Option<usize>,
    #[allow(dead_code)]
    is_reducible: bool,
    is_root: bool,
    nesting_level: usize,
    #[allow(dead_code)]
    counter: usize,
    #[allow(dead_code)]
    depth_level: usize,
}

impl SimpleLoop {
    fn new(bb: Option<usize>, is_reducible: bool) -> SimpleLoop {
        let mut result = SimpleLoop {
            basic_blocks: Vec::new(),
            children: Vec::new(),
            parent: None,
            header: bb,
            is_reducible,
            is_root: false,
            nesting_level: 0,
            counter: 0,
            depth_level: 0,
        };
        if let Some(block) = bb {
            set_add(&mut result.basic_blocks, block);
        }
        result
    }

    fn add_node(&mut self, bb: usize) {
        set_add(&mut self.basic_blocks, bb);
    }

    fn set_nesting_level(&mut self, level: usize) {
        self.nesting_level = level;
        if level == 0 {
            self.is_root = true;
        }
    }
}

struct LoopStructureGraph {
    root: usize,
    loops: Vec<SimpleLoop>,
    loop_counter: usize,
}

impl LoopStructureGraph {
    fn new() -> LoopStructureGraph {
        let mut lsg = LoopStructureGraph { root: 0, loops: Vec::new(), loop_counter: 0 };
        let mut root = SimpleLoop::new(None, true);
        root.set_nesting_level(0);
        root.counter = lsg.loop_counter;
        lsg.loop_counter += 1;
        lsg.root = lsg.loops.len();
        lsg.loops.push(root);
        lsg
    }

    fn create_new_loop(&mut self, bb: usize, is_reducible: bool) -> usize {
        let mut created = SimpleLoop::new(Some(bb), is_reducible);
        created.counter = self.loop_counter;
        self.loop_counter += 1;
        let index = self.loops.len();
        self.loops.push(created);
        index
    }

    /// SimpleLoop.setParent: also adds the child to the parent's children set.
    fn set_parent(&mut self, child: usize, parent: usize) {
        self.loops[child].parent = Some(parent);
        set_add(&mut self.loops[parent].children, child);
    }

    fn calculate_nesting_level(&mut self) {
        // Link up all first-level loops to the artificial root node.
        for i in 0..self.loops.len() {
            if !self.loops[i].is_root && self.loops[i].parent.is_none() {
                self.set_parent(i, self.root);
            }
        }
        self.calculate_nesting_level_rec(self.root, 0);
    }

    fn calculate_nesting_level_rec(&mut self, current: usize, depth: usize) {
        self.loops[current].depth_level = depth;
        let mut i = 0;
        while i < self.loops[current].children.len() {
            let child = self.loops[current].children[i];
            self.calculate_nesting_level_rec(child, depth + 1);
            let level = self.loops[current].nesting_level.max(1 + self.loops[child].nesting_level);
            self.loops[current].set_nesting_level(level);
            i += 1;
        }
    }

    fn num_loops(&self) -> usize {
        self.loops.len()
    }
}

// ---- UnionFindNode ----------------------------------------------------------------

struct UnionFindNode {
    parent: usize,
    bb: Option<usize>,
    loop_ref: Option<usize>,
    dfs_number: usize,
}

impl UnionFindNode {
    fn new() -> UnionFindNode {
        UnionFindNode { parent: NIL, bb: None, loop_ref: None, dfs_number: 0 }
    }
}

/// Vector<UnionFindNode> used as a work list, with AWFY's O(1) removeFirst.
struct WorkList {
    items: Vec<usize>,
    first: usize,
}

impl WorkList {
    fn remove_first(&mut self) -> Option<usize> {
        if self.first >= self.items.len() {
            return None;
        }
        self.first += 1;
        Some(self.items[self.first - 1])
    }
}

// ---- HavlakLoopFinder -----------------------------------------------------------

struct HavlakLoopFinder<'a> {
    cfg: &'a ControlFlowGraph,
    lsg: &'a mut LoopStructureGraph,
    non_back_preds: Vec<Vec<usize>>,
    back_preds: Vec<Vec<usize>>,
    number: IdentityDictionary,
    max_size: usize,
    header: Vec<usize>,
    kinds: Vec<BasicBlockClass>,
    last: Vec<usize>,
    /// nodes[i] is union-find node i; node handles are indices into this Vec.
    nodes: Vec<UnionFindNode>,
}

impl<'a> HavlakLoopFinder<'a> {
    fn new(cfg: &'a ControlFlowGraph, lsg: &'a mut LoopStructureGraph) -> HavlakLoopFinder<'a> {
        HavlakLoopFinder {
            cfg,
            lsg,
            non_back_preds: Vec::new(),
            back_preds: Vec::new(),
            number: IdentityDictionary::new(),
            max_size: 0,
            header: Vec::new(),
            kinds: Vec::new(),
            last: Vec::new(),
            nodes: Vec::new(),
        }
    }

    fn is_ancestor(&self, w: usize, v: usize) -> bool {
        w <= v && v <= self.last[w]
    }

    /// UnionFindNode.findSet with AWFY's path compression: every collected node's
    /// parent becomes the parent the start node had when the search began.
    fn find_set(&mut self, start: usize) -> usize {
        let mut node_list: Vec<usize> = Vec::new();
        let mut node = start;
        loop {
            let parent = self.nodes[node].parent;
            if node == parent {
                break;
            }
            if parent != self.nodes[parent].parent {
                node_list.push(node);
            }
            node = parent;
        }
        let first = self.nodes[start].parent;
        for &item in node_list.iter() {
            self.nodes[item].parent = first;
        }
        node
    }

    fn do_dfs(&mut self, current_node: usize, current: usize) -> usize {
        let cfg: &'a ControlFlowGraph = self.cfg;
        let n = &mut self.nodes[current];
        n.parent = current;
        n.bb = Some(current_node);
        n.dfs_number = current;
        n.loop_ref = None;
        self.number.at_put(current_node, cfg.hash_of(current_node), current);

        let mut last_id = current;
        let outer_blocks = &cfg.blocks[current_node].out_edges;
        for i in 0..outer_blocks.len() {
            let target = outer_blocks[i];
            if self.number.at(target, cfg.hash_of(target)).expect("block numbered") == UNVISITED {
                last_id = self.do_dfs(target, last_id + 1);
            }
        }
        self.last[current] = last_id;
        last_id
    }

    fn init_all_nodes(&mut self) {
        let cfg: &'a ControlFlowGraph = self.cfg;
        for entry in cfg.basic_block_map.iter() {
            match *entry {
                Some(bb) => self.number.at_put(bb, cfg.hash_of(bb), UNVISITED),
                None => self.number.at_put(NULL_BLOCK, 0, UNVISITED),
            }
        }
        self.do_dfs(cfg.start_node.expect("start node"), 0);
    }

    fn identify_edges(&mut self, size: usize) {
        for w in 0..size {
            self.header[w] = 0;
            self.kinds[w] = BasicBlockClass::BbNonHeader;
            match self.nodes[w].bb {
                None => self.kinds[w] = BasicBlockClass::BbDead,
                Some(node_w) => self.process_edges(node_w, w),
            }
        }
    }

    fn process_edges(&mut self, node_w: usize, w: usize) {
        let cfg: &'a ControlFlowGraph = self.cfg;
        let in_edges = &cfg.blocks[node_w].in_edges;
        if !in_edges.is_empty() {
            for i in 0..in_edges.len() {
                let node_v = in_edges[i];
                let v = self.number.at(node_v, cfg.hash_of(node_v)).expect("block numbered");
                if v != UNVISITED {
                    if self.is_ancestor(w, v) {
                        self.back_preds[w].push(v);
                    } else {
                        set_add(&mut self.non_back_preds[w], v);
                    }
                }
            }
        }
    }

    fn find_loops(&mut self) {
        if self.cfg.start_node.is_none() {
            return;
        }
        let size = self.cfg.num_nodes();

        self.non_back_preds = Vec::new();
        self.back_preds = Vec::new();
        self.number.remove_all();
        if size > self.max_size {
            self.header = vec![0; size];
            self.kinds = vec![BasicBlockClass::BbTop; size];
            self.last = vec![0; size];
            self.nodes = Vec::with_capacity(size);
            self.max_size = size;
        }

        for i in 0..size {
            self.non_back_preds.push(Vec::new());
            self.back_preds.push(Vec::new());
            if i < self.nodes.len() {
                self.nodes[i] = UnionFindNode::new();
            } else {
                self.nodes.push(UnionFindNode::new());
            }
        }

        self.init_all_nodes();
        self.identify_edges(size);

        // Start node is root of all other loops.
        self.header[0] = 0;

        // Step c: visit nodes in reverse DFS preorder, so inner loop headers
        // are processed before outer ones.
        for w in (0..size).rev() {
            // this is 'P' in Havlak's paper
            let mut node_pool: Vec<usize> = Vec::new();
            let Some(node_w) = self.nodes[w].bb else { continue };

            self.step_d(w, &mut node_pool);

            let mut work_list = WorkList { items: Vec::new(), first: 0 };
            for &niter in node_pool.iter() {
                work_list.items.push(niter);
            }
            if !node_pool.is_empty() {
                self.kinds[w] = BasicBlockClass::BbReducible;
            }

            while let Some(x) = work_list.remove_first() {
                // Step e: an entry that avoids w makes it an irreducible loop header.
                let non_back_size = self.non_back_preds[self.nodes[x].dfs_number].len();
                if non_back_size > MAX_NON_BACK_PREDS {
                    return;
                }
                self.step_e_process_non_back_preds(w, &mut node_pool, &mut work_list, x);
            }

            // Collapse the SCC into one node and link in a loop descriptor.
            if !node_pool.is_empty() || self.kinds[w] == BasicBlockClass::BbSelf {
                let created = self.lsg.create_new_loop(node_w, self.kinds[w] != BasicBlockClass::BbIrreducible);
                self.set_loop_attributes(w, &node_pool, created);
            }
        }
    }

    fn step_e_process_non_back_preds(&mut self, w: usize, node_pool: &mut Vec<usize>, work_list: &mut WorkList, x: usize) {
        let x_number = self.nodes[x].dfs_number;
        // Vector.forEach rereads the size, so additions during the walk are visited.
        let mut i = 0;
        while i < self.non_back_preds[x_number].len() {
            let y = self.non_back_preds[x_number][i];
            let ydash = self.find_set(y);
            let ydash_number = self.nodes[ydash].dfs_number;
            if !self.is_ancestor(w, ydash_number) {
                self.kinds[w] = BasicBlockClass::BbIrreducible;
                set_add(&mut self.non_back_preds[w], ydash_number);
            } else if ydash_number != w && !node_pool.iter().any(|&e| e == ydash) {
                work_list.items.push(ydash);
                node_pool.push(ydash);
            }
            i += 1;
        }
    }

    fn set_loop_attributes(&mut self, w: usize, node_pool: &[usize], created: usize) {
        self.nodes[w].loop_ref = Some(created);
        for &node in node_pool.iter() {
            let dfs = self.nodes[node].dfs_number;
            self.header[dfs] = w;
            self.nodes[node].parent = w;
            // Nested loops are not added, but linked together.
            match self.nodes[node].loop_ref {
                Some(inner) => self.lsg.set_parent(inner, created),
                None => self.lsg.loops[created].add_node(self.nodes[node].bb.expect("pooled node has a block")),
            }
        }
    }

    fn step_d(&mut self, w: usize, node_pool: &mut Vec<usize>) {
        let mut i = 0;
        while i < self.back_preds[w].len() {
            let v = self.back_preds[w][i];
            if v != w {
                let representative = self.find_set(v);
                node_pool.push(representative);
            } else {
                self.kinds[w] = BasicBlockClass::BbSelf;
            }
            i += 1;
        }
    }
}

// ---- LoopTesterApp ----------------------------------------------------------------

struct LoopTesterApp {
    cfg: ControlFlowGraph,
    lsg: LoopStructureGraph,
}

impl LoopTesterApp {
    fn new() -> LoopTesterApp {
        let mut app = LoopTesterApp { cfg: ControlFlowGraph::new(), lsg: LoopStructureGraph::new() };
        app.cfg.create_node(0);
        app
    }

    /// Four blocks forming an if/then/else diamond.
    fn build_diamond(&mut self, start: u32) -> u32 {
        let bb0 = start;
        self.cfg.new_edge(bb0, bb0 + 1);
        self.cfg.new_edge(bb0, bb0 + 2);
        self.cfg.new_edge(bb0 + 1, bb0 + 3);
        self.cfg.new_edge(bb0 + 2, bb0 + 3);
        bb0 + 3
    }

    fn build_connect(&mut self, start: u32, end: u32) {
        self.cfg.new_edge(start, end);
    }

    fn build_straight(&mut self, start: u32, n: u32) -> u32 {
        for i in 0..n {
            self.build_connect(start + i, start + i + 1);
        }
        start + n
    }

    /// A simple loop with two diamonds in it.
    fn build_base_loop(&mut self, from: u32) -> u32 {
        let header = self.build_straight(from, 1);
        let diamond1 = self.build_diamond(header);
        let d11 = self.build_straight(diamond1, 1);
        let diamond2 = self.build_diamond(d11);
        let mut footer = self.build_straight(diamond2, 1);
        self.build_connect(diamond2, d11);
        self.build_connect(diamond1, header);
        self.build_connect(footer, from);
        footer = self.build_straight(footer, 1);
        footer
    }

    fn main(&mut self, num_dummy_loops: u32, find_loop_iterations: u32, par_loops: u32, ppar_loops: u32, pppar_loops: u32) -> (usize, usize) {
        self.construct_simple_cfg();
        self.add_dummy_loops(num_dummy_loops);
        self.construct_cfg(par_loops, ppar_loops, pppar_loops);

        // Do loop recognition once, then findLoopIterations more times on fresh graphs.
        find_loops(&self.cfg, &mut self.lsg);
        for _ in 0..find_loop_iterations {
            let mut lsg = LoopStructureGraph::new();
            find_loops(&self.cfg, &mut lsg);
            black_box(&lsg);
        }

        self.lsg.calculate_nesting_level();
        (self.lsg.num_loops(), self.cfg.num_nodes())
    }

    fn construct_cfg(&mut self, par_loops: u32, ppar_loops: u32, pppar_loops: u32) {
        let mut n = 2u32;
        for _parlooptrees in 0..par_loops {
            self.cfg.create_node(n + 1);
            self.build_connect(2, n + 1);
            n += 1;
            for _i in 0..ppar_loops {
                let top = n;
                n = self.build_straight(n, 1);
                for _j in 0..pppar_loops {
                    n = self.build_base_loop(n);
                }
                let bottom = self.build_straight(n, 1);
                self.build_connect(n, top);
                n = bottom;
            }
            self.build_connect(n, 1);
        }
    }

    fn add_dummy_loops(&mut self, num_dummy_loops: u32) {
        for _dummyloop in 0..num_dummy_loops {
            find_loops(&self.cfg, &mut self.lsg);
        }
    }

    fn construct_simple_cfg(&mut self) {
        self.cfg.create_node(0);
        self.build_base_loop(0);
        self.cfg.create_node(1);
        self.cfg.new_edge(0, 2);
    }
}

/// LoopTesterApp.findLoops: a fresh HavlakLoopFinder for every call.
fn find_loops(cfg: &ControlFlowGraph, lsg: &mut LoopStructureGraph) {
    let mut finder = HavlakLoopFinder::new(cfg, lsg);
    finder.find_loops();
}

// ---- Driver -------------------------------------------------------------------------

/// Havlak.verifyResult: expected loop count for each INNER; nodes are always 5213.
fn oracle_loops(inner: u64) -> Option<usize> {
    match inner {
        15000 => Some(46602),
        1500 => Some(6102),
        150 => Some(2052),
        15 => Some(1647),
        1 => Some(1605),
        _ => None,
    }
}
const ORACLE_NODES: usize = 5213;

fn parse_decimal(name: &str, text: &str) -> Result<u64, String> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{name} must be a nonnegative decimal integer, got {text:?}"));
    }
    text.parse::<u64>().map_err(|_| format!("{name} is out of range: {text:?}"))
}

fn run() -> Result<String, String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 4 {
        return Err("usage: havlak INNER WARMUP SAMPLES".to_string());
    }
    let inner = parse_decimal("INNER", &args[1])?;
    let warmup = parse_decimal("WARMUP", &args[2])?;
    let samples = parse_decimal("SAMPLES", &args[3])?;
    if samples < 1 {
        return Err("SAMPLES must be at least 1".to_string());
    }
    let expected_loops = oracle_loops(inner).ok_or_else(|| format!("no oracle result for INNER {inner}"))?;
    let total = warmup.checked_add(samples).ok_or("WARMUP + SAMPLES overflows")?;
    let inner = inner as u32;

    let mut result_first: Option<u64> = None;
    let mut result_last = 0u64;
    let mut ns_per_step: Vec<u64> = Vec::new();
    let mut allocations: Vec<Counters> = Vec::new();

    for k in 0..total {
        let before = Counters::read();
        let start = Instant::now();
        // The app is dropped inside the timed region, as a local of AWFY's
        // innerBenchmarkLoop is, and as the agentlang step destroys its app.
        let (loops, nodes) = {
            let mut app = LoopTesterApp::new();
            black_box(app.main(black_box(inner), 50, 10, 10, 5))
        };
        let elapsed = start.elapsed();
        let after = Counters::read();

        if loops != expected_loops || nodes != ORACLE_NODES {
            return Err(format!(
                "invocation {k}: got loops={loops} nodes={nodes}, expected loops={expected_loops} nodes={ORACLE_NODES} for INNER {inner}"
            ));
        }
        let packed = loops as u64 * 4294967296 + nodes as u64;
        result_first.get_or_insert(packed);
        result_last = packed;
        if k >= warmup {
            ns_per_step.push(u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX));
            allocations.push(after.since(before));
        }
    }

    let ns: Vec<String> = ns_per_step.iter().map(|t| t.to_string()).collect();
    let allocs: Vec<String> = allocations
        .iter()
        .map(|a| {
            format!(
                "{{\"alloc_calls\": {}, \"realloc_calls\": {}, \"dealloc_calls\": {}, \"requested_bytes\": {}}}",
                a.alloc_calls, a.realloc_calls, a.dealloc_calls, a.requested_bytes
            )
        })
        .collect();
    Ok(format!(
        "{{\"result\": {}, \"result_final\": {}, \"ns_per_step\": [{}], \"allocations\": [{}]}}",
        result_first.unwrap_or(0),
        result_last,
        ns.join(", "),
        allocs.join(", ")
    ))
}

fn main() {
    match run() {
        Ok(line) => println!("{line}"),
        Err(message) => {
            eprintln!("havlak: {message}");
            std::process::exit(1);
        }
    }
}
