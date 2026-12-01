# The JSON report

Every build and play writes a JSON report beside its log: `launcher/logs/<job>-<UTC time>.events.jsonl` next to
`<job>-<UTC time>.log`. `xmem-launcher setup … --json` and `xmem-launcher run … --json` print the same lines on
stdout and nothing else. The log keeps the scripts' own output; the report says what happened.

One JSON object per line. Every object starts with:

| Field | Meaning |
|---|---|
| `v` | Format version, `1`. A reader skips lines with a version it does not know. |
| `t` | What the line is: `run`, `step`, `fix`, `progress`, `error`, `end`. |
| `at` | Milliseconds since the run began. |

Readers ignore fields they do not know; new fields can appear without a version change.

## `run`: first line

```json
{"v":1,"t":"run","at":0,"job":"setup","steps":["mesa","vkd3d"],"log":"/…/setup-20261201-200833.log","launcher":"0.1.3","upstream":"59af180…"}
```

`job` is `build` (the window's Build: fetch, checkout, every step), `setup`, `shaders` or `play`. `steps` are the
steps the job plans, by setup.sh's names (`sdk`, `dlls`, `mesa`, `vkd3d`, `wine`, `prefix`, `victory`, `fsr4`) or
the launcher's (`shaders`, `play`). `upstream` is the commit built or played, when known.

## `step`

```json
{"v":1,"t":"step","at":1302,"step":"vkd3d","state":"start"}
{"v":1,"t":"step","at":1403,"step":"vkd3d","state":"failed","secs":0}
```

`state` is `start`, then `done`, `failed` or `cancelled` with the step's `secs`. Besides the planned steps, a build
reports `source` (fetch and checkout) and `prerequisites` (the launcher's check for build tools).

## `fix`: a launcher fix for the step

```json
{"v":1,"t":"fix","at":12,"step":"mesa","id":"wayland-scanner","applied":true,"why":"the system's wayland-scanner 1.24.0 is older than 1.25.0; …"}
```

Before a setup.sh step, the launcher decides each of its fixes (`assets/fixes.json`): newer build tools for systems
whose own are too old for upstream's pins. `applied` false means the system is new enough. An applied fix builds
its tool once into the launcher's cache and gives it to the step through `PKG_CONFIG_PATH`.

## `progress`

```json
{"v":1,"t":"progress","at":601,"step":"mesa","done":2,"total":3}
```

Ninja's `[n/m]` for Mesa and vkd3d-proton, the shader preparation's `n of total` for Play. `total` 0: unknown.

## `error`: why the job is failing

```json
{"v":1,"t":"error","at":1403,"step":"vkd3d","kind":"missing-tools","tools":["glslangValidator"],"packages":{"arch":["glslang"]}}
```

| `kind` | Fields | When |
|---|---|---|
| `missing-tools` | `tools`, `packages` (by distribution: `arch`) | The build needs tools the system lacks |
| `no-game` | | No game dump is set for the profile |
| `not-built` | | Nothing is built yet |
| `low-memory` | `available_mib` | Not enough free memory to play |
| `setup` | `text` | setup.sh refused (changed dependency checkout, unexpected download) |
| `exit` | `code` | The script stopped and said nothing the launcher recognises; `code` may be null |
| `fix` | `id`, `text` | A launcher fix could not build its tool |

## `end`: last line

```json
{"v":1,"t":"end","at":1403,"status":"failed","secs":1,"message":"Missing build tools: glslangValidator. Install them with: yay -S glslang"}
```

`status` is `done`, `failed` or `cancelled`; `message` (failed only) is what the window shows. A Play the launcher
leaves running (it closes when the game starts) has no `end`: the report stops at `play`'s `start`.
