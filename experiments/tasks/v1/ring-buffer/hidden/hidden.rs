use task::*;

#[test]
fn push_when_full_returns_evicted() {
    let mut b = RingBuffer::new(2);
    b.push(1);
    b.push(2);
    assert_eq!(b.push(3), Some(1));
    assert_eq!(b.push(4), Some(2));
    assert_eq!(b.to_vec(), vec![3, 4]);
}

#[test]
fn capacity_zero_holds_nothing() {
    let mut b = RingBuffer::new(0);
    assert_eq!(b.push(7), Some(7));
    assert_eq!(b.len(), 0);
    assert!(b.is_empty());
    assert_eq!(b.pop(), None);
    assert_eq!(b.to_vec(), Vec::<i32>::new());
}

#[test]
fn capacity_one() {
    let mut b = RingBuffer::new(1);
    assert_eq!(b.push('x'), None);
    assert_eq!(b.push('y'), Some('x'));
    assert_eq!(b.to_vec(), vec!['y']);
}

#[test]
fn interleaved_push_pop_wraps_correctly() {
    let mut b = RingBuffer::new(3);
    for i in 0..=100 {
        b.push(i);
        if i % 3 == 0 {
            b.pop();
        }
    }
    assert_eq!(b.len(), 3);
    assert_eq!(b.to_vec(), vec![98, 99, 100]);
}

#[test]
fn pop_on_new_buffer() {
    let mut b: RingBuffer<String> = RingBuffer::new(5);
    assert_eq!(b.pop(), None);
    assert_eq!(b.to_vec(), Vec::<String>::new());
}

#[test]
fn evicted_value_is_owned_and_intact() {
    let mut b = RingBuffer::new(1);
    b.push(String::from("first"));
    assert_eq!(b.push(String::from("second")), Some(String::from("first")));
}
