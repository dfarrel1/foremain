use task::*;

#[test]
fn push_and_pop_in_order() {
    let mut b = RingBuffer::new(3);
    b.push(1);
    b.push(2);
    assert_eq!(b.pop(), Some(1));
    assert_eq!(b.pop(), Some(2));
    assert_eq!(b.pop(), None);
}

#[test]
fn overwrites_oldest_when_full() {
    let mut b = RingBuffer::new(3);
    for i in 1..=5 {
        b.push(i);
    }
    assert_eq!(b.to_vec(), vec![3, 4, 5]);
    assert_eq!(b.len(), 3);
}

#[test]
fn len_and_capacity() {
    let mut b = RingBuffer::new(4);
    assert!(b.is_empty());
    assert_eq!(b.capacity(), 4);
    b.push("a");
    assert_eq!(b.len(), 1);
    assert!(!b.is_empty());
}

#[test]
fn push_below_capacity_returns_none() {
    let mut b = RingBuffer::new(2);
    assert_eq!(b.push(10), None);
    assert_eq!(b.push(20), None);
}
