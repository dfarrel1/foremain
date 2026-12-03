# Split one CSV line

Write a function that splits a single line of comma-separated values into its fields,
following the quoting rules of RFC 4180.

```rust
pub fn split_csv_line(line: &str) -> Option<Vec<String>>
```

- Fields are separated by commas. A line with `k` commas outside quotes has `k + 1`
  fields; fields may be empty.
- A field is either unquoted or quoted. An unquoted field is any text without commas
  or double quotes. A quoted field starts and ends with a double quote (`"`), directly
  adjacent to the separating commas or the line ends; inside it, commas are ordinary
  characters and a doubled quote (`""`) stands for one literal quote character.
- The returned fields hold the field content with the enclosing quotes removed and
  doubled quotes turned into single ones.
- The line contains no line breaks.

Return `Some(fields)` for a line that follows these rules and `None` for one that does
not (for example, a quoted field that is never closed). It must never panic.

Example: `a,"b,c",d` gives `["a", "b,c", "d"]`.
