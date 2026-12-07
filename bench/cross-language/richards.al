// Richards scheduler, derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// Task and packet links are generational handles; handler data is a closed
// polymorphic family rather than a stored native function pointer.
struct Packet {
    link: Option<Handle<Packet>>,
    identity: usize,
    kind: u32,
    datum: u32,
    data: [u32; 4],
}

struct IdleData { control: u32, count: u32 }
struct WorkerData { destination: usize, count: u32 }
struct HandlerData { work: Option<Handle<Packet>>, device: Option<Handle<Packet>> }
struct DeviceData { pending: Option<Handle<Packet>> }
enum TaskData {
    Idle(IdleData),
    Worker(WorkerData),
    Handler(HandlerData),
    Device(DeviceData),
}
struct Task {
    link: Option<Handle<Task>>,
    identity: usize,
    priority: u32,
    input: Option<Handle<Packet>>,
    packet_pending: bool,
    waiting: bool,
    holding: bool,
    data: TaskData,
}
struct Scheduler {
    packets: Arena<Packet>,
    tasks: Arena<Task>,
    table: [Option<Handle<Task>>; 6],
    head: Option<Handle<Task>>,
    current: Option<Handle<Task>>,
    identity: usize,
    queued: u64,
    held: u64,
}
struct State { checksum: u64, size: u32 }

cell richards { state: State; caps: []; }
fn richards.init() -> State { return State { checksum: 0, size: 1000 }; }

// AWFY's append walks the linked queue; a packet is detached before enqueue.
fn append(inout s: Scheduler, head: Option<Handle<Packet>>, packet: Handle<Packet>) -> Option<Handle<Packet>> {
    s.packets[packet].link = None;
    if is_none(head) { return Some(packet); }
    let mut tail = unwrap(head);
    while is_some(s.packets[tail].link) {
        tail = unwrap(s.packets[tail].link);
    }
    s.packets[tail].link = Some(packet);
    return head;
}
fn packet(inout s: Scheduler, link: Option<Handle<Packet>>, id: usize, kind: u32) -> Option<Handle<Packet>> {
    return Some(arena_alloc(inout s.packets, Packet { link: link, identity: id, kind: kind, datum: 0, data: [0; 4] }));
}
fn add_task(inout s: Scheduler, id: usize, priority: u32, input: Option<Handle<Packet>>, waiting: bool, data: TaskData) -> void {
    let task = arena_alloc(inout s.tasks, Task {
        link: s.head, identity: id, priority: priority, input: input,
        packet_pending: is_some(input), waiting: waiting, holding: false, data: data,
    });
    s.head = Some(task);
    s.table[id] = Some(task);
}
fn hold_self(inout s: Scheduler) -> Option<Handle<Task>> {
    let current = unwrap(s.current);
    s.held += 1;
    s.tasks[current].holding = true;
    return s.tasks[current].link;
}
fn mark_waiting(inout s: Scheduler) -> Option<Handle<Task>> {
    let current = unwrap(s.current);
    s.tasks[current].waiting = true;
    return Some(current);
}
fn release(inout s: Scheduler, id: usize) -> Option<Handle<Task>> {
    let target = unwrap(s.table[id]);
    let current = unwrap(s.current);
    s.tasks[target].holding = false;
    if s.tasks[target].priority > s.tasks[current].priority { return Some(target); }
    return Some(current);
}
fn queue_packet(inout s: Scheduler, work: Handle<Packet>) -> Option<Handle<Task>> {
    let target = unwrap(s.table[s.packets[work].identity]);
    let current = unwrap(s.current);
    s.queued += 1;
    s.packets[work].link = None;
    s.packets[work].identity = s.identity;
    if is_none(s.tasks[target].input) {
        s.tasks[target].input = Some(work);
        s.tasks[target].packet_pending = true;
        if s.tasks[target].priority > s.tasks[current].priority { return Some(target); }
    } else {
        let old = s.tasks[target].input;
        let new = append(inout s, old, work);
        s.tasks[target].input = new;
    }
    return Some(current);
}
fn run_idle(inout s: Scheduler, task: Handle<Task>, old: IdleData) -> Option<Handle<Task>> {
    let mut data = old;
    data.count -= 1;
    if data.count == 0 {
        s.tasks[task].data = TaskData::Idle(data);
        return hold_self(inout s);
    }
    if (data.control & 1) == 0 {
        data.control = data.control / 2;
        s.tasks[task].data = TaskData::Idle(data);
        return release(inout s, 4);
    }
    data.control = (data.control / 2) ^ 53256;
    s.tasks[task].data = TaskData::Idle(data);
    return release(inout s, 5);
}
fn run_worker(inout s: Scheduler, task: Handle<Task>, old: WorkerData, message: Option<Handle<Packet>>) -> Option<Handle<Task>> {
    if is_none(message) { return mark_waiting(inout s); }
    let work = unwrap(message);
    let mut data = old;
    if data.destination == 2 { data.destination = 3; } else { data.destination = 2; }
    s.packets[work].identity = data.destination;
    s.packets[work].datum = 0;
    for i in 0usize..4usize {
        data.count += 1;
        if data.count > 26 { data.count = 1; }
        s.packets[work].data[i] = 64 + data.count;
    }
    s.tasks[task].data = TaskData::Worker(data);
    return queue_packet(inout s, work);
}
fn run_handler(inout s: Scheduler, task: Handle<Task>, old: HandlerData, message: Option<Handle<Packet>>) -> Option<Handle<Task>> {
    let mut data = old;
    match message {
        Some(msg) => {
            if s.packets[msg].kind == 1 {
                data.work = append(inout s, data.work, msg);
            } else {
                data.device = append(inout s, data.device, msg);
            }
        }
        None => {}
    }
    if is_none(data.work) {
        s.tasks[task].data = TaskData::Handler(data);
        return mark_waiting(inout s);
    }
    let work = unwrap(data.work);
    let count = s.packets[work].datum;
    if count >= 4 {
        data.work = s.packets[work].link;
        s.tasks[task].data = TaskData::Handler(data);
        return queue_packet(inout s, work);
    }
    if is_none(data.device) {
        s.tasks[task].data = TaskData::Handler(data);
        return mark_waiting(inout s);
    }
    let device = unwrap(data.device);
    data.device = s.packets[device].link;
    s.packets[device].datum = s.packets[work].data[cast<usize>(count)];
    s.packets[work].datum = count + 1;
    s.tasks[task].data = TaskData::Handler(data);
    return queue_packet(inout s, device);
}
fn run_device(inout s: Scheduler, task: Handle<Task>, old: DeviceData, message: Option<Handle<Packet>>) -> Option<Handle<Task>> {
    let mut data = old;
    if is_none(message) {
        if is_none(data.pending) { return mark_waiting(inout s); }
        let work = unwrap(data.pending);
        data.pending = None;
        s.tasks[task].data = TaskData::Device(data);
        return queue_packet(inout s, work);
    }
    data.pending = message;
    s.tasks[task].data = TaskData::Device(data);
    return hold_self(inout s);
}
fn run_task(inout s: Scheduler, task: Handle<Task>) -> Option<Handle<Task>> {
    let mut message: Option<Handle<Packet>> = None;
    if s.tasks[task].packet_pending && s.tasks[task].waiting && !s.tasks[task].holding {
        let work = unwrap(s.tasks[task].input);
        message = Some(work);
        s.tasks[task].input = s.packets[work].link;
        if is_none(s.tasks[task].input) {
            s.tasks[task].packet_pending = false;
        } else {
            s.tasks[task].packet_pending = true;
        }
        s.tasks[task].waiting = false;
        s.tasks[task].holding = false;
    }
    let data = s.tasks[task].data;
    match data {
        TaskData::Idle(value) => { return run_idle(inout s, task, value); }
        TaskData::Worker(value) => { return run_worker(inout s, task, value, message); }
        TaskData::Handler(value) => { return run_handler(inout s, task, value, message); }
        TaskData::Device(value) => { return run_device(inout s, task, value, message); }
    }
}
fn richards.step(inout state: State, dt: f64) -> void {
    assert state.size > 0;
    let mut s = Scheduler {
        packets: arena_new(), tasks: arena_new(), table: [None; 6], head: None,
        current: None, identity: 0, queued: 0, held: 0,
    };
    add_task(inout s, 0, 0, None, false, TaskData::Idle(IdleData { control: 1, count: state.size }));
    let mut work = packet(inout s, None, 1, 1);
    work = packet(inout s, work, 1, 1);
    add_task(inout s, 1, 1000, work, true, TaskData::Worker(WorkerData { destination: 2, count: 0 }));
    work = packet(inout s, None, 4, 0);
    work = packet(inout s, work, 4, 0);
    work = packet(inout s, work, 4, 0);
    add_task(inout s, 2, 2000, work, true, TaskData::Handler(HandlerData { work: None, device: None }));
    work = packet(inout s, None, 5, 0);
    work = packet(inout s, work, 5, 0);
    work = packet(inout s, work, 5, 0);
    add_task(inout s, 3, 3000, work, true, TaskData::Handler(HandlerData { work: None, device: None }));
    add_task(inout s, 4, 4000, None, true, TaskData::Device(DeviceData { pending: None }));
    add_task(inout s, 5, 5000, None, true, TaskData::Device(DeviceData { pending: None }));
    s.current = s.head;
    while is_some(s.current) {
        let current = unwrap(s.current);
        if s.tasks[current].holding || (!s.tasks[current].packet_pending && s.tasks[current].waiting) {
            s.current = s.tasks[current].link;
        } else {
            s.identity = s.tasks[current].identity;
            s.current = run_task(inout s, current);
        }
    }
    assert arena_len(in s.tasks) == 6;
    assert arena_len(in s.packets) == 8;
    state.checksum = s.queued * 4294967296u64 + s.held;
}
