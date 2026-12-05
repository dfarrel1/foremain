use std::collections::VecDeque;

/// A fixed-capacity FIFO buffer that discards its oldest item to make room when full.
pub struct RingBuffer<T> {
    items: VecDeque<T>,
    capacity: usize,
}

impl<T> RingBuffer<T> {
    /// Makes an empty buffer holding at most `capacity` items (0 is allowed).
    pub fn new(capacity: usize) -> Self {
        RingBuffer { items: VecDeque::with_capacity(capacity), capacity }
    }

    /// The capacity given to `new`.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The number of items currently held.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the buffer holds no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Adds `item` as the newest item. Returns the item that left the buffer as a
    /// result of this call, if any. The buffer never exceeds its capacity.
    pub fn push(&mut self, item: T) -> Option<T> {
        if self.capacity == 0 {
            return Some(item);
        }
        let evicted = if self.items.len() == self.capacity {
            self.items.pop_front()
        } else {
            None
        };
        self.items.push_back(item);
        evicted
    }

    /// Removes and returns the oldest item.
    pub fn pop(&mut self) -> Option<T> {
        self.items.pop_front()
    }

    /// Clones of the held items, oldest first.
    pub fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.items.iter().cloned().collect()
    }
}
