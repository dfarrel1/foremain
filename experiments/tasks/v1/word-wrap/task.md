# Greedy word wrap

Write a function that wraps text into lines no wider than a given width.

```rust
pub fn wrap(text: &str, width: usize) -> Vec<String>
```

- A word is a maximal run of non-whitespace characters. Any run of whitespace
  (spaces, tabs, newlines) separates words and is otherwise discarded.
- Words are placed greedily: each line takes as many words as fit, in order, joined by
  exactly one space. A line never starts or ends with a space.
- Width is measured in characters (Unicode scalar values), not bytes.
- A word longer than `width` is not broken: it goes on a line of its own.
- Text with no words produces no lines.

Example: `wrap("the quick brown fox", 10)` gives `["the quick", "brown fox"]`.
