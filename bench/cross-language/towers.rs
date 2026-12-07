// Rust ports of Are We Fast Yet's Towers benchmark (MIT, see AWFY-LICENSE.md).

fn move_disks(count: u32, from: usize, to: usize, move_top_disk: &mut impl FnMut(usize, usize)) {
    if count == 1 {
        move_top_disk(from, to);
    } else {
        let spare = 3 - from - to;
        move_disks(count - 1, from, spare, move_top_disk);
        move_top_disk(from, to);
        move_disks(count - 1, spare, to, move_top_disk);
    }
}

#[cfg(not(towers_arena))]
fn run() -> u64 {
    type Link = Option<Box<Disk>>;
    struct Disk {
        size: u32,
        next: Link,
    }

    fn push(pile: &mut Link, mut disk: Box<Disk>) {
        if let Some(top) = pile {
            assert!(disk.size < top.size, "Towers: larger disk on smaller disk");
        }
        disk.next = pile.take();
        *pile = Some(disk);
    }

    fn pop(pile: &mut Link) -> Box<Disk> {
        let mut disk = pile.take().expect("Towers: empty pile");
        *pile = disk.next.take();
        disk
    }

    let mut piles: [Link; 3] = [None, None, None];
    for size in (0..=13).rev() {
        push(&mut piles[0], Box::new(Disk { size, next: None }));
    }
    let mut moves = 0;
    move_disks(13, 0, 1, &mut |from, to| {
        let disk = pop(&mut piles[from]);
        push(&mut piles[to], disk);
        moves += 1;
    });
    assert_eq!(pop(&mut piles[0]).size, 13);
    for size in 0..13 {
        assert_eq!(pop(&mut piles[1]).size, size);
    }
    assert!(piles.iter().all(Option::is_none));
    moves
}

#[cfg(towers_arena)]
mod arena {
    const NIL: u32 = u32::MAX;

    #[derive(Clone, Copy)]
    struct Handle {
        index: u32,
        generation: u32,
    }

    struct Disk {
        size: u32,
        next: Option<Handle>,
    }

    struct Arena {
        slots: Vec<Disk>,
        generations: Vec<u32>,
        free_head: u32,
        live: u32,
    }

    impl Arena {
        fn new() -> Self {
            Self {
                slots: Vec::new(),
                generations: Vec::new(),
                free_head: NIL,
                live: 0,
            }
        }

        fn allocate(&mut self, size: u32) -> Handle {
            let disk = Disk { size, next: None };
            let index = if self.free_head == NIL {
                let high = self.slots.len();
                if high == self.slots.capacity() {
                    let additional = high.max(8);
                    self.slots.reserve_exact(additional);
                    self.generations.reserve_exact(additional);
                }
                self.slots.push(disk);
                self.generations.push(0);
                high
            } else {
                let index = self.free_head as usize;
                self.free_head = self.slots[index].size;
                self.slots[index] = disk;
                index
            };
            self.live += 1;
            self.generations[index] += 1;
            Handle {
                index: index as u32,
                generation: self.generations[index],
            }
        }

        fn checked_index(&self, handle: Handle) -> usize {
            let index = handle.index as usize;
            assert!(
                handle.generation & 1 == 1
                    && self.generations.get(index) == Some(&handle.generation),
                "Towers: stale disk handle"
            );
            index
        }

        fn get(&self, handle: Handle) -> &Disk {
            &self.slots[self.checked_index(handle)]
        }

        fn get_mut(&mut self, handle: Handle) -> &mut Disk {
            let index = self.checked_index(handle);
            &mut self.slots[index]
        }

        fn release(&mut self, handle: Handle) {
            let index = self.checked_index(handle);
            // A freed slot stores the next free index in its size field.
            self.slots[index].size = self.free_head;
            self.free_head = handle.index;
            self.generations[index] += 1;
            self.live -= 1;
        }
    }

    fn pop(disks: &mut Arena, pile: &mut Option<Handle>) -> Handle {
        let disk = pile.expect("Towers: empty pile");
        *pile = disks.get_mut(disk).next.take();
        disk
    }

    fn push(disks: &mut Arena, pile: &mut Option<Handle>, disk: Handle) {
        if let Some(top) = pile {
            assert!(
                disks.get(disk).size < disks.get(*top).size,
                "Towers: larger disk on smaller disk"
            );
        }
        disks.get_mut(disk).next = *pile;
        *pile = Some(disk);
    }

    fn free_disk(disks: &mut Arena, pile: &mut Option<Handle>, expected_size: u32) {
        let disk = pop(disks, pile);
        assert_eq!(disks.get(disk).size, expected_size);
        disks.release(disk);
    }

    pub fn run() -> u64 {
        let mut disks = Arena::new();
        let mut piles = [None; 3];
        for size in (0..=13).rev() {
            let disk = disks.allocate(size);
            push(&mut disks, &mut piles[0], disk);
        }
        let mut moves = 0;
        super::move_disks(13, 0, 1, &mut |from, to| {
            let disk = pop(&mut disks, &mut piles[from]);
            push(&mut disks, &mut piles[to], disk);
            moves += 1;
        });
        free_disk(&mut disks, &mut piles[0], 13);
        for size in 0..13 {
            free_disk(&mut disks, &mut piles[1], size);
        }
        assert!(piles.iter().all(Option::is_none));
        assert_eq!(disks.live, 0, "Towers: arena did not reclaim every disk");
        moves
    }
}

#[cfg(towers_arena)]
use arena::run;

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(_: u32) -> u64 {
    let moves = run();
    assert_eq!(moves, 8191, "Towers oracle mismatch");
    moves
}
