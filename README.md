# Vader

Runs one Xbox Series title natively on a Windows PC. The title's x86-64 code
runs on the processor. The layer provides the console's system calls and
translates the graphics to Direct3D 12. A fork of VIctory-NVIDIA. See
[docs/credits.md](docs/credits.md).

The repository holds no game files. The layer works from a copy of the game
that the user supplies. See [docs/asset-policy.md](docs/asset-policy.md).

## State (1 December 2026)

Measured on an RTX 2080 Ti, a Ryzen 7 5800X3D and 32 GB of RAM, version 0.1.1:

| Place | Frames a second |
|---|---|
| Indoors | 13 to 14 |
| Terrace | about 18, with the card at about 59 ms a frame |

- There is no ray tracing. An estimate replaces bounce light and
  reflections.
- Two of eight starts froze when the world was entered.
- The code of `main` is 0.1.1's, unchanged. The diff
  `git diff vader-0.1.1 main -- apps crates` is empty.
- `work/vader-fixes` fixes host lists left open and boolean selects written
  as and/or, with their tests. Reviewed as code, not run in the game. The
  translator fault behind program 35 is not fixed.
- `work/vader-renderer` holds our own renderer (`crates/vader-gpu`). It has
  not drawn the title yet and is not reviewed.

## Build and play

Requirements: Windows 11, [Rust](https://rustup.rs), the Visual Studio Build
Tools with "Desktop development with C++", 32 GB of RAM.

```powershell
cargo build --release --locked -p victory
target\release\victory.exe get-dlss                                      # once: fetch NVIDIA's files
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --series-s --preload  # once: bake the shaders
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --series-s
```

F1 opens the settings in the game. Logs are under `%LOCALAPPDATA%\victory\logs`.
A build with a new cache folder must be preloaded before it is judged.

Ready-to-run builds are on the
[Releases](https://github.com/Melow-code/Vader/releases) page.

## Check

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask policy
```

## Layout

| Folder | What it holds |
|---|---|
| `apps/victory` | the program and its launcher |
| `crates/` | loader, system calls, graphics, shader translation, file formats |
| `docs/` | [how Vader works](docs/how-vader-works.md), [how the title makes a frame](docs/title-frame.md), [versions](docs/vader-versions.md) and notes |
| `scripts/` | fetchers of NVIDIA's, AMD's and Microsoft's files, a log reader |
| `xtask` | the asset policy check |

## License

GPL-3.0-or-later. See [LICENSE](LICENSE). The one file not covered is named in
[docs/asset-policy.md](docs/asset-policy.md).
