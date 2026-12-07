// Richards scheduler derived from Are We Fast Yet? (see AWFY-LICENSE.md).
#[derive(Clone, Copy)]
struct Packet {
    link: Option<usize>,
    identity: usize,
    kind: u8,
    datum: usize,
    data: [usize; 4],
}
#[derive(Clone, Copy)]
enum TaskData {
    Idle {
        control: usize,
        count: usize,
    },
    Worker {
        destination: usize,
        count: usize,
    },
    Handler {
        work: Option<usize>,
        device: Option<usize>,
    },
    Device {
        pending: Option<usize>,
    },
}
struct Task {
    link: Option<usize>,
    identity: usize,
    priority: usize,
    input: Option<usize>,
    pending: bool,
    waiting: bool,
    holding: bool,
    data: TaskData,
}
struct Scheduler {
    packets: Vec<Packet>,
    tasks: Vec<Task>,
    table: [Option<usize>; 6],
    head: Option<usize>,
    current: Option<usize>,
    identity: usize,
    queued: u64,
    held: u64,
}
impl Scheduler {
    fn new() -> Self {
        Self {
            packets: Vec::new(),
            tasks: Vec::new(),
            table: [None; 6],
            head: None,
            current: None,
            identity: 0,
            queued: 0,
            held: 0,
        }
    }
    fn packet(&mut self, link: Option<usize>, identity: usize, kind: u8) -> Option<usize> {
        let n = self.packets.len();
        self.packets.push(Packet {
            link,
            identity,
            kind,
            datum: 0,
            data: [0; 4],
        });
        Some(n)
    }
    fn append(&mut self, head: Option<usize>, p: usize) -> Option<usize> {
        self.packets[p].link = None;
        let Some(mut tail) = head else {
            return Some(p);
        };
        while let Some(next) = self.packets[tail].link {
            tail = next;
        }
        self.packets[tail].link = Some(p);
        head
    }
    fn add(
        &mut self,
        identity: usize,
        priority: usize,
        input: Option<usize>,
        waiting: bool,
        data: TaskData,
    ) {
        let n = self.tasks.len();
        self.tasks.push(Task {
            link: self.head,
            identity,
            priority,
            input,
            pending: input.is_some(),
            waiting,
            holding: false,
            data,
        });
        self.head = Some(n);
        self.table[identity] = Some(n);
    }
    fn hold(&mut self) -> Option<usize> {
        self.held += 1;
        let t = self.current.unwrap();
        self.tasks[t].holding = true;
        self.tasks[t].link
    }
    fn wait(&mut self) -> Option<usize> {
        let t = self.current.unwrap();
        self.tasks[t].waiting = true;
        Some(t)
    }
    fn release(&mut self, id: usize) -> Option<usize> {
        let t = self.table[id].unwrap();
        self.tasks[t].holding = false;
        if self.tasks[t].priority > self.tasks[self.current.unwrap()].priority {
            Some(t)
        } else {
            self.current
        }
    }
    fn queue(&mut self, p: usize) -> Option<usize> {
        let t = self.table[self.packets[p].identity].unwrap();
        self.queued += 1;
        self.packets[p].link = None;
        self.packets[p].identity = self.identity;
        if self.tasks[t].input.is_none() {
            self.tasks[t].input = Some(p);
            self.tasks[t].pending = true;
            if self.tasks[t].priority > self.tasks[self.current.unwrap()].priority {
                return Some(t);
            }
        } else {
            self.tasks[t].input = self.append(self.tasks[t].input, p);
        }
        self.current
    }
    fn run(&mut self, t: usize) -> Option<usize> {
        let mut message = None;
        if self.tasks[t].pending && self.tasks[t].waiting && !self.tasks[t].holding {
            let p = self.tasks[t].input.unwrap();
            message = Some(p);
            self.tasks[t].input = self.packets[p].link;
            self.tasks[t].pending = self.tasks[t].input.is_some();
            self.tasks[t].waiting = false;
            self.tasks[t].holding = false;
        }
        match self.tasks[t].data {
            TaskData::Idle {
                mut control,
                mut count,
            } => {
                count -= 1;
                if count == 0 {
                    self.tasks[t].data = TaskData::Idle { control, count };
                    return self.hold();
                }
                let target;
                if control & 1 == 0 {
                    control /= 2;
                    target = 4;
                } else {
                    control = (control / 2) ^ 53256;
                    target = 5;
                }
                self.tasks[t].data = TaskData::Idle { control, count };
                self.release(target)
            }
            TaskData::Worker {
                mut destination,
                mut count,
            } => {
                let Some(p) = message else {
                    return self.wait();
                };
                destination = if destination == 2 { 3 } else { 2 };
                self.packets[p].identity = destination;
                self.packets[p].datum = 0;
                for i in 0..4 {
                    count += 1;
                    if count > 26 {
                        count = 1;
                    }
                    self.packets[p].data[i] = 64 + count;
                }
                self.tasks[t].data = TaskData::Worker { destination, count };
                self.queue(p)
            }
            TaskData::Handler {
                mut work,
                mut device,
            } => {
                if let Some(p) = message {
                    if self.packets[p].kind == 1 {
                        work = self.append(work, p);
                    } else {
                        device = self.append(device, p);
                    }
                }
                let Some(w) = work else {
                    self.tasks[t].data = TaskData::Handler { work, device };
                    return self.wait();
                };
                let count = self.packets[w].datum;
                if count >= 4 {
                    work = self.packets[w].link;
                    self.tasks[t].data = TaskData::Handler { work, device };
                    return self.queue(w);
                }
                let Some(d) = device else {
                    self.tasks[t].data = TaskData::Handler { work, device };
                    return self.wait();
                };
                device = self.packets[d].link;
                self.packets[d].datum = self.packets[w].data[count];
                self.packets[w].datum = count + 1;
                self.tasks[t].data = TaskData::Handler { work, device };
                self.queue(d)
            }
            TaskData::Device { mut pending } => {
                if let Some(p) = message {
                    pending = Some(p);
                    self.tasks[t].data = TaskData::Device { pending };
                    self.hold()
                } else if let Some(p) = pending {
                    pending = None;
                    self.tasks[t].data = TaskData::Device { pending };
                    self.queue(p)
                } else {
                    self.wait()
                }
            }
        }
    }
    fn schedule(&mut self) {
        self.current = self.head;
        while let Some(t) = self.current {
            if self.tasks[t].holding || (!self.tasks[t].pending && self.tasks[t].waiting) {
                self.current = self.tasks[t].link;
            } else {
                self.identity = self.tasks[t].identity;
                self.current = self.run(t);
            }
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(size: u32) -> u64 {
    assert!(size > 0);
    let mut s = Scheduler::new();
    s.add(
        0,
        0,
        None,
        false,
        TaskData::Idle {
            control: 1,
            count: size as usize,
        },
    );
    let mut p = None;
    for _ in 0..2 {
        p = s.packet(p, 1, 1);
    }
    s.add(
        1,
        1000,
        p,
        true,
        TaskData::Worker {
            destination: 2,
            count: 0,
        },
    );
    p = None;
    for _ in 0..3 {
        p = s.packet(p, 4, 0);
    }
    s.add(
        2,
        2000,
        p,
        true,
        TaskData::Handler {
            work: None,
            device: None,
        },
    );
    p = None;
    for _ in 0..3 {
        p = s.packet(p, 5, 0);
    }
    s.add(
        3,
        3000,
        p,
        true,
        TaskData::Handler {
            work: None,
            device: None,
        },
    );
    s.add(4, 4000, None, true, TaskData::Device { pending: None });
    s.add(5, 5000, None, true, TaskData::Device { pending: None });
    s.schedule();
    (s.queued << 32) | s.held
}
