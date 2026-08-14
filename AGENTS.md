# AGENTS.md

## Project Overview

`skt` is a CLI tool for tracking Skånetrafiken bus positions via
the Trafiklab REST API. The core use case is monitoring when a bus's
GPS becomes active before a scheduled departure from its first stop,
so you do not have to keep the app open.

The Trafiklab REST API (`realtime-api.trafiklab.se/v1`) provides all
functionality: departures, arrivals, stop search, trip details, and
real-time status. A single free API key from [trafiklab.se](https://trafiklab.se)
is sufficient. Bronze tier is enough for casual use.

## Build System

- **Language:** Rust (stable)
- **Package manager:** Cargo

### Dependencies

Managed via `Cargo.toml`. Key crates:

| Crate            | Purpose                                    |
| ---------------- | ------------------------------------------ |
| `clap`           | CLI argument parsing (derive)              |
| `reqwest`        | HTTP client (JSON API)                     |
| `serde` / `serde_json` | JSON parsing (Trafiklab REST API)   |
| `chrono`         | Date / time handling                       |
| `colored`        | Terminal colors (CLI only)                 |
| `tokio`          | Async runtime                              |
| `axum`           | HTTP server + SSE (`skt-api` binary only)  |

## Build

The repo is a Cargo workspace with three crates: `core/` (shared GTFS-RT
parsing and Trafiklab REST client), `api/` (`skt-api` server binary) and
`cli/` (`skt` CLI binary).

The CLI requires a running server (default http://127.0.0.1:8080,
override with `SKT_API_URL` or `-u`). Run without installing:

```sh
cargo run -p skt-api
```

```sh
cargo run -p skt -- watch 121120000307556479
```

Build debug (all crates):

```sh
cargo build
```

Build release:

```sh
cargo build --release
```

Binaries are at `./target/release/skt` and `./target/release/skt-api`.

Install the CLI:

```sh
cargo install --path cli
```

## Coding Conventions

### Rust

- **Edition:** 2024
- **4-space indentation**
- **Naming:** `snake_case` for functions, variables, and modules
- **Naming:** `PascalCase` for types, enums, and structs
- **Naming:** `SCREAMING_SNAKE_CASE` for constants
- Prefer `Option`/`Result` over panics
- Use `eprintln!` for status/error messages (stderr)
- Use `colored::Colorize` for terminal output styling
- Keep modules flat in `src/` : no subdirectories unless the project
  grows significantly

### Shell Scripts

- Always use `#!/bin/sh` shebang
- Scripts must be POSIX compliant (no bashisms)

### Markdown

- Wrap text at **max 80 columns**
- **Exceptions:** Tables and code blocks can exceed 80 columns
- Use standard Markdown with fenced code blocks and language hints
- Do not use em dashes (`—`). Use a colon or rewrite.
- Each shell command gets its own fenced code block

### CLI Examples

- Prefer short flags when the CLI provides them.
- Combine boolean short flags, for example `-vr` instead of `-v -r`.
- Use long flags only when no short form exists or the user explicitly
  asks for the descriptive form.

## Source Layout

```
skt/
  core/src/          Shared GTFS-RT parsing + Trafiklab REST client
  api/src/           axum server: poller, cache, /api/v1 routes
    routes/          trips.rs, stops.rs (control.rs later)
  cli/src/           CLI entry point, output rendering, configuration
  skills/
    skanetrafik/     Bundled skill (SKILL.md)
```

## API Details

### Trafiklab REST API

JSON API served from `realtime-api.trafiklab.se/v1`. The OpenAPI spec
is at:

```
https://www.trafiklab.se/openapi/trafiklab-apis.yml
```

All endpoints require `?key={api_key}`. Key endpoints:

| Endpoint                         | Description                    |
| -------------------------------- | ------------------------------ |
| `GET /stops/name/{searchValue}`  | Search stops by name           |
| `GET /stops/list`                | List all stops                 |
| `GET /departures/{stopId}`       | Current departures at stop     |
| `GET /departures/{stopId}/{dt}`  | Departures at specific time    |
| `GET /arrivals/{stopId}`         | Current arrivals at stop       |
| `GET /arrivals/{stopId}/{dt}`    | Arrivals at specific time      |
| `GET /trips/{tripId}/{startDate}`| Trip details (all stops)       |

All responses are JSON. The `tripId` from departures/arrivals can be
used with the trip details endpoint to check `is_realtime` status.

### API Keys

Configured on `skt-api`, not in the CLI. Two keys from
[trafiklab.se](https://trafiklab.se) (free on bronze): REST key for the
Trafiklab Realtime APIs product, GTFS key for GTFS Sweden 3 Realtime.
The server seeds its SQLite key pool once from `SKANETRAFIK_API_KEY_GTFS`
and `SKANETRAFIK_API_KEY_REST` env vars on first start; afterwards keys
are managed at runtime via the `/api/v1/keys` control API or the `skt
add-key` / `rm-key` commands. Every upstream request is accounted per key
over a rolling 30-day window, with automatic failover between keys.

## Behavioral Guidelines

Reduce common LLM coding mistakes. Bias toward caution over speed.
For trivial tasks, use judgment.

### Think Before Coding

- State assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them, do not pick silently.
- If something is unclear, stop. Name what is confusing. Ask.

### Simplicity First

Minimum code that solves the problem. Nothing speculative.

- No features beyond what was asked.
- No abstractions for single-use code.
- If you write 200 lines and it could be 50, rewrite it.

### Surgical Changes

Touch only what you must. Clean up only your own mess.

- Do not "improve" adjacent code, comments, or formatting.
- Do not refactor things that are not broken.
- Match existing style, even if you would do it differently.
- Remove imports/variables/functions that YOUR changes made unused.
- Do not remove pre-existing dead code unless asked.

### Goal-Driven Execution

Transform tasks into verifiable goals:

- "Add a subcommand" means: wire it in `main.rs`, add a module, test
  the CLI flow end-to-end.
- "Fix the bug" means: reproduce it, fix it, verify the happy path.

## Versioning

Every commit containing a code, dependency, or build-system change must
increase the package version in `Cargo.toml`. Then run Cargo so it
regenerates the matching package version in `Cargo.lock`; do not edit
the lockfile version by hand.

- Default to a patch increment for each code change.
- Use a minor or major increment only when the user explicitly requests
  or approves it. Do not infer a minor or major bump from the change
  type.
- Documentation-only commits do not require a version increment.
- Keep `Cargo.toml` and `Cargo.lock` versions synchronized.
- Before starting the next milestone, tag the completed version and
  then bump to the user-approved next version.

## Commit Messages

Follow [Conventional Commits](https://www.conventionalcommits.org/) with
the 50/72 rule.

### Format

```
<type>: <subject>

<body>

<footer>
```

- **Subject:** max 50 characters, imperative mood, no period
- **Body:** wrapped at 72 characters, optional
- **Blank line** between subject and body
- **No co-author trailers** (`Co-Authored-By:` is forbidden)
- **No em dashes** (`—`). Use a colon or rewrite the sentence

### Types

| Type       | Use                                |
| ---------- | ---------------------------------- |
| `feat`     | New feature or module              |
| `fix`      | Bug fix                            |
| `docs`     | Documentation only                 |
| `chore`    | Build, deps, config, housekeeping  |
| `ci`       | CI/CD changes                      |
| `refactor` | Code change without feature or fix |
| `test`     | Adding or changing tests           |
| `style`    | Formatting, whitespace, semicolons |

### Examples

Good:

```
feat: add watch subcommand to track bus GPS activation

Poll REST API trip endpoint every 10 seconds and alert when
is_realtime becomes true.
```

```
fix: handle gzip decompression on protobuf feeds

Samtrafiken responses are gzip-compressed. Add decompression before
parsing.
```

```
chore: add reqwest and prost dependencies
```

Bad:

```
added a new thing              # no type, lowercase, vague
feat: add watch                 # no body for a significant change
feat: add watch command.        # trailing period
feat: add watch — it polls      # em dash not allowed
```

## Committing

Stage changes:

```sh
git add -A
```

Commit:

```sh
git commit -m "type: subject"
```

For multi-line messages:

```sh
git commit -m "type: subject

body line 1
body line 2"
```

## Tagging

This project uses semantic versioning for releases.

### Creating a tag

Before writing a release tag, inspect the previous annotated tag for
style and level of detail:

```sh
git tag -l --sort=-version:refname
```

```sh
git show v0.1.0
```

Create an annotated tag with a concise summary of the release. Do not
use only `Release vX.Y.Z` as the entire message. Start with that title,
then summarize the important user-visible features, fixes, compatibility
changes, and validation performed.

```sh
git tag -a v0.1.1 -m "Release v0.1.1

- Add watch subcommand for tracking bus GPS activation.
- Add departures subcommand for stop departure boards.
- Validate with build and manual API test."
```

Push the tag:

```sh
git push origin v0.1.1
```

Tag messages follow the same rules as commit messages: no em dashes,
wrapped at 72 characters.

### Tag naming

| Version  | Meaning                              |
| -------- | ------------------------------------ |
| `v0.x.0` | Minor changes, breaking API          |
| `v0.x.y` | Patch changes, backward-compatible   |
| `v1.x.0` | Major release                        |

### When to tag

- After a feature or fix that changes the CLI interface
- Before sharing the binary with others
- When Cargo.toml or build system changes could affect downstream
  users

### Listing tags

```sh
git tag -l
```

### Deleting a tag

Delete the local tag:

```sh
git tag -d v0.1.0
```

Remove the remote tag:

```sh
git push origin --delete v0.1.0
```

## Branching

For local development:

```sh
git checkout -b feat/add-watch
```

Branch naming:

| Prefix   | Use           |
| -------- | ------------- |
| `feat/`  | New feature   |
| `fix/`   | Bug fix       |
| `chore/` | Housekeeping  |
| `docs/`  | Documentation |

## Common Commands

| Command                 | Use                               |
| ----------------------- | --------------------------------- |
| `git log --oneline -10` | Recent history                    |
| `git diff --staged`     | Check staged changes              |
| `git status`            | Current state                     |
| `git reset HEAD~1`      | Undo last commit (keep changes)   |
| `git rebase -i HEAD~3`  | Interactive rebase last 3 commits |

## Checklist Before Committing

- [ ] Code compiles: `cargo build`
- [ ] Code changes bump the package version
- [ ] `Cargo.toml` and `Cargo.lock` versions match
- [ ] Commit message follows 50/72 rule
- [ ] Conventional commit type used
- [ ] No co-author trailers
- [ ] No em dashes
- [ ] No large unchanged regions reformatted
- [ ] No speculative code or unused imports
