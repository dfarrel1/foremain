# foreleaf conformance corpus

Pages that `foremain leaf check` must pass and pages it must refuse (docs/foreleaf.md section 3). `cargo test -p foremain-leaf --test conformance` runs them.

| Directory | Holds | A conforming tool |
|---|---|---|
| `pass/` | Pages that check clean, each with a `.json` of its digest, data and controls | A reader extracts the same data and controls and computes the same digest |
| `source/` | The data or hand-written page each passing page is built from | A generator given the same source writes the same bytes |
| `refuse/` | Pages that must be refused, each named for the one code it gives | A checker refuses each page with that code and no other |

LEAF-040, a page over 2 MiB, is made in memory by the test rather than stored here. The files are kept byte for byte (`.gitattributes`), because a page's digest is the SHA-256 of its bytes.
