# Script output fixtures

Synthetic output in the shapes upstream `main`'s scripts and sources print, for the parser and runner tests. Written
from the code (setup.sh, run.sh, env.sh, apps/victory/src/warm.rs), not from anyone's logs. Paths are placeholders
(`/SRC` the checkout, `/HOME` the user's home, `/GAME` the dump). Nothing here comes from the game.

| File | Where the lines come from |
|---|---|
| `setup-ok.txt` | setup.sh: `fetch`, `source_of`, `step_*` echo lines; cargo's own progress from build.sh |
| `setup-missing-tools.txt` | setup.sh `step_tools` |
| `setup-mesa-failed.txt` | setup.sh `logged`: on failure it prints the last 30 lines of deps/mesa.log |
| `setup-dirty-deps.txt` | setup.sh `source_of` refusing local changes |
| `mesa-ninja.txt` | what deps/mesa.log holds while meson/ninja run |
| `setup-bad-download.txt` | setup.sh `fetch` rejecting a SHA-256 mismatch |
| `run-play.txt` | run.sh `Runtime:` line, then warm.rs's warm-up lines, then the game starting |
| `run-shaders.txt` | run.sh shaders: warm.rs discovery and progress |
| `run-no-game.txt`, `run-not-built.txt`, `run-low-memory.txt` | run.sh's refusals |

Re-check these whenever upstream changes one of those messages.
