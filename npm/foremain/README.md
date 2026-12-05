# foremain (npm)

```sh
npx foremain audit
```

prints a receipt of the time and money your AI coding agents wasted in the last 7 days, read from the session logs already on your machine (Claude Code, Codex, pi). It is read-only and opens no network connection.

This package holds no binary and runs no install script. Its one file downloads the foremAIn release archive for your computer into a temporary directory, checks its SHA-256 against the release's `SHA256SUMS`, runs it with your arguments, and removes the directory. Source and the full tool: https://github.com/dfarrel1/foremain
