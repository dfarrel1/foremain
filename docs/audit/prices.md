# Prices used by `foremain audit`

US dollars per million tokens, standard API rates, read on 4 December 2026. `foremain audit` (design section 35.4) multiplies token counts from local logs by these rates. `crates/foremain/src/audit/prices.rs` holds the same rows; `cargo test -p foremain audit::prices` fails when they differ.

A model is matched by its id as the harness recorded it, after removing a date suffix (`-20260401`) and a provider prefix (`anthropic/`, `openai/`, `google/`). A model not listed here is counted in tokens and shown as `not priced`.

## Anthropic

Source: https://platform.claude.com/docs/en/about-claude/pricing (model pricing table). Cache write is the 5-minute write rate. <!-- no-personal: allow -->

| Model id | Input | Cache write | Cache read | Output | Note |
|---|---|---|---|---|---|
| claude-fable-5-2 | 8.00 | 10.00 | 0.20 | 40.00 | |
| claude-mythos-5-2 | 8.00 | 10.00 | 0.20 | 40.00 | |
| claude-fable-5-1 | 10.00 | 12.50 | 0.25 | 50.00 | |
| claude-mythos-5-1 | 10.00 | 12.50 | 0.25 | 50.00 | |
| claude-fable-5 | 10.00 | 12.50 | 1.00 | 50.00 | |
| claude-mythos-5 | 10.00 | 12.50 | 1.00 | 50.00 | |
| claude-opus-5-5 | 4.00 | 5.00 | 0.20 | 20.00 | |
| claude-opus-5 | 5.00 | 6.25 | 0.50 | 25.00 | |
| claude-opus-4-8 | 5.00 | 6.25 | 0.50 | 25.00 | |
| claude-opus-4-7 | 5.00 | 6.25 | 0.50 | 25.00 | |
| claude-opus-4-6 | 5.00 | 6.25 | 0.50 | 25.00 | |
| claude-opus-4-5 | 5.00 | 6.25 | 0.50 | 25.00 | |
| claude-opus-4-1 | 15.00 | 18.75 | 1.50 | 75.00 | |
| claude-opus-4 | 15.00 | 18.75 | 1.50 | 75.00 | |
| claude-sonnet-5-5 | 2.00 | 2.50 | 0.10 | 10.00 | |
| claude-sonnet-5 | 2.00 | 2.50 | 0.20 | 10.00 | |
| claude-sonnet-4-6 | 3.00 | 3.75 | 0.30 | 15.00 | |
| claude-sonnet-4-5 | 3.00 | 3.75 | 0.30 | 15.00 | |
| claude-sonnet-4 | 3.00 | 3.75 | 0.30 | 15.00 | |
| claude-haiku-5-5 | 0.10 | 0.125 | 0.01 | 0.50 | prompt up to 100,000 tokens |
| claude-haiku-5-5 (over 100k) | 0.50 | 0.625 | 0.05 | 2.50 | prompt over 100,000 tokens, counting cache reads and writes |
| claude-haiku-4-5 | 1.00 | 1.25 | 0.10 | 5.00 | |

## OpenAI

Source: https://developers.openai.com/api/docs/pricing (standard tier). OpenAI bills no separate cache write; cache write is the input rate. <!-- no-personal: allow -->

| Model id | Input | Cache write | Cache read | Output | Note |
|---|---|---|---|---|---|
| gpt-5.6-sol | 5.00 | 5.00 | 0.50 | 30.00 | |
| gpt-5.6-terra | 2.00 | 2.00 | 0.20 | 12.00 | |
| gpt-5.6-luna | 0.20 | 0.20 | 0.02 | 1.20 | |
| gpt-5.5 | 5.00 | 5.00 | 0.50 | 30.00 | context under 272,000 tokens |
| gpt-5.5 (over 272k) | 10.00 | 10.00 | 1.00 | 45.00 | context over 272,000 tokens |
| gpt-5.4 | 2.50 | 2.50 | 0.25 | 15.00 | context under 272,000 tokens |
| gpt-5.4 (over 272k) | 5.00 | 5.00 | 0.50 | 22.50 | context over 272,000 tokens |
| gpt-5.4-mini | 0.75 | 0.75 | 0.075 | 4.50 | |
| gpt-5.4-nano | 0.20 | 0.20 | 0.02 | 1.25 | |
| gpt-5.3-codex | 1.75 | 1.75 | 0.175 | 14.00 | |
| gpt-5.2 | 1.75 | 1.75 | 0.175 | 14.00 | |
| gpt-5.1 | 1.25 | 1.25 | 0.125 | 10.00 | |
| gpt-5 | 1.25 | 1.25 | 0.125 | 10.00 | |
| gpt-5-mini | 0.25 | 0.25 | 0.025 | 2.00 | |
| gpt-5-nano | 0.05 | 0.05 | 0.005 | 0.40 | |

## Google

Source: https://aistudio.google.com/docs/pricing (paid tier, standard; text input). Cache storage per hour is not counted. Cache write is the input rate. <!-- no-personal: allow -->

| Model id | Input | Cache write | Cache read | Output | Note |
|---|---|---|---|---|---|
| gemini-3.1-pro-preview | 2.00 | 2.00 | 0.20 | 12.00 | prompt up to 200,000 tokens |
| gemini-3.1-pro-preview (over 200k) | 4.00 | 4.00 | 0.40 | 18.00 | prompt over 200,000 tokens |
| gemini-3.8-flash | 0.75 | 0.75 | 0.075 | 3.75 | rate through 31 December 2026 |
| gemini-3.6-flash | 0.75 | 0.75 | 0.075 | 3.75 | rate through 31 December 2026 |
| gemini-3-flash-preview | 0.50 | 0.50 | 0.05 | 3.00 | |
| gemini-3.5-flash-lite | 0.30 | 0.30 | 0.03 | 2.50 | |
| gemini-3.1-flash-lite | 0.25 | 0.25 | 0.025 | 1.50 | |
| gemini-2.5-flash-lite | 0.10 | 0.10 | 0.01 | 0.40 | |
