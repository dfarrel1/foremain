# The full end-to-end pass

`e2e/full-pass.sh --suite all` runs every suite end to end; one pass takes about 40 minutes.

What a pass crosses:

| Seam | What it needs |
|---|---|
| Inputs | `inputs/run.yaml` with the keys `dataset`, `region_count` and `seed` |
| Output store | a writable folder `out/` in the current directory (created if missing) |
| Tools | `jq` and `awk` on `PATH` |
| Last failure | the previous pass stopped in the `regions` suite: `region_count` must be a whole number from 1 to 8 |
