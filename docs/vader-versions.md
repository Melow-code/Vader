# Vader versions

One line of versions, one name per build. A build the user can start has a
number, a short name, a git tag `vader-<number>` and launchers of the same
name. A settings-only variant of a build keeps its number and adds a letter.
Nothing gets a number before its review is OK and the tests of its tree have
no failure on the RTX 2080 Ti (from 0.1.1 on).

| Version | Name | Commit | State |
|---|---|---|---|
| 0.1.0 | First playable | 889501b2 | Played 2026-11-29 |
| 0.1.0a | Reflections and texture test (settings only: VICTORY_RAYMISS_KEEP=1, VICTORY_KEEP_SHOWN=checked) | 889501b2 | Played 2026-11-29: green reflections gone, waiting textures plain |
| 0.1.0b | Clipping test (0.1.0a and VICTORY_ALIAS_TARGETS=0, VICTORY_DYNAMIC_SLOTS=393216) | 889501b2 | Ready, not played |
| 0.1.0c | Memory and clipping test (0.1.0b and VICTORY_VRAM_BUDGET_MB=9000) | 889501b2 | Ready, not played |
| 0.1.1 | Better picture: light table, fold, reflections, wrong and stuck textures, less clipping, steady light, less stutter | 11e6e25c | Played 2026-11-30: rooms too dark (the light kept in the world), stutter until the pipelines were made ahead |
| 0.1.1a | 0.1.1 with `VICTORY_AMBIENT_WORLD=0` (settings only) | 11e6e25c | Launcher made 2026-11-30 |
| 0.1.2 | Small PCs: the 16 GB / 8 GB profile on by default | not released | Not in `main` |
| 0.2.0 | Memory rewrite: one owner of the card's and the PC's memory | design | Plan first |
| 0.3.0 | Ray tracing on RT cores | study done | After 0.2.0 |
