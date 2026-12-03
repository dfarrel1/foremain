/// A fixed-capacity FIFO buffer that discards its oldest item to make room when full.
pub struct RingBuffer<T> {
    _items: Vec<T>,
}

impl<T> RingBuffer<T> {
    /// Makes an empty buffer holding at most `capacity` items (0 is allowed).
    pub fn new(capacity: usize) -> Self {
        let _ = capacity;
        todo!()
    }

    /// The capacity given to `new`.
    pub fn capacity(&self) -> usize {
        todo!()
    }

    /// The number of items currently held.
    pub fn len(&self) -> usize {
        todo!()
    }

    /// Whether the buffer holds no items.
    pub fn is_empty(&self) -> bool {
        todo!()
    }

    /// Adds `item` as the newest item. Returns the item that left the buffer as a
    /// result of this call, if any. The buffer never exceeds its capacity.
    pub fn push(&mut self, item: T) -> Option<T> {
        let _ = item;
        todo!()
    }

    /// Removes and returns the oldest item.
    pub fn pop(&mut self) -> Option<T> {
        todo!()
    }

    /// Clones of the held items, oldest first.
    pub fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        todo!()
    }
}
