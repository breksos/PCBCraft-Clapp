# PCBCraft as a clapp

This repository is [PCBCraft](https://github.com/tangency-labs/pcbcraft) made into a Clatch app
on [clappkit](https://github.com/arfium/clappkit). The version imported is in `UPSTREAM`;
`scripts/update-upstream.ps1` brings in a newer release as one commit. Upstream's own docs
(`AGENTS.md`, `docs/`) still apply; this page is only what the clapp adds.

```text
person ── clicks, keys ──▶ PCBCraft window ─┐
                                            ├─▶ one project, one undo history
agent ── pcbcraft-agent <verb> ──▶ the window's live connection ─┘
Clatch ◀── control pipe: register, signals ── the window
```

- `pcbcraft app` is what Clatch launches (`apps/pcbcraft/src/clatch.rs`). Started any other way
  it asks Clatch to start it. It connects to the launcher, answers ping and shutdown, and tells
  the agent what the person does (`crates/app/src/person.rs`: signals `view` and `edited`).
- Under Clatch everything the app writes (settings, recovery copies, caches, the diagnostics log)
  lives in `CLATCH_DATA_DIR`.
- `pcbcraft-agent <verb>` (`apps/pcbcraft-agent`) is the agent's CLI. It finds the running window
  through `connection.json` in that folder and calls the same commands the window does, through the
  live MCP command path, so the agent's edits share the person's undo history. Without a window it
  fails with "PCBCraft is not running".
- Upstream's bundled `pcbcraft --cli` (ERC, DRC, output recipes on a file) is separate and is not
  part of the clapp's grants.

## The verbs are the grants

Each verb in `clapp/clatch.json` is its own permission. `pcbcraft-agent help` lists exactly those
verbs (a test checks it). `do <command> [key=value]...` reaches every other design command of the
editor; `tools [word]` lists them.

## Packing

- Windows: `clapp/pack.ps1`, built by `.github/workflows/clapp.yml`.
- macOS (arm64 and x64): `clapp/pack-macos.sh`, built by `.github/workflows/clapp-macos.yml`.

Both package `pcbcraft` and `pcbcraft-agent` (release profile, default features) with the licence
files, then smoke-test the packed CLI. Nothing is published.
