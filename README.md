# Clipflow

A Windows app that finds content for your social brands, turns it into finished short videos, and leaves you to review and approve.

- [Setup: AI, YouTube, Instagram](docs/setup.md)
- [Everyday use](docs/using.md)

**Get the installer:** open the newest green "Windows build" under the repository's Actions tab, download `clipflow-installer` and run the setup file inside.

## Development

| Folder | Contents |
|---|---|
| `crates/engine` | All logic: data, jobs, sources, AI, rendering, publishing |
| `src-tauri` | Window, tray and installer |
| `ui` | React interface |
| `crates/dev-bridge` | HTTP access to the engine for tests. Never shipped |
| `tests` | End-to-end tests with simulated platforms and AI |

Needs Rust, Node 22 and FFmpeg.

```bash
npm ci && npm ci --prefix ui && npm run build --prefix ui && cargo build -p clipflow-dev-bridge
```

```bash
node --no-warnings tests/run.mjs --quiet
```

`.github/workflows/windows.yml` builds and tests the installer on real Windows.
