# Flight analysis

Agents that read one flight's telemetry and say what went wrong, why, and what to do about it.
ZipFlight runs them from the Replay window ("Analysis") or with `zf analyze`.

A whole log does not fit a model's context, and a model that has spent its context on raw
numbers reasons poorly about them. So the work is split:

```
                        ZipFlight (the driver)                       aiSlang (the agents)
 ┌──────────────────────────────────────────────────────┐
 │ 1. digest per group: statistics, limits crossed,     │   request   ┌────────────┐
 │    parameters, events                                 ├────────────▶│ power      │──┐
 │                                                       │             │ vibration  │  │ tools:
 │ 2. checks every citation of every reply against the  │◀────────────┤ motors     │  │ zipflight__metric_stats,
 │    log                                                │ GroupReport │ control    │  │ …find_intervals, …spectrum,
 │                                                       │             │ estimation │  │ …correlate, …
 │ 3. hands the checked reports to the Analyzer          │             │ pilot      │  ▼
 │                                                       │             │ system     │ zf mcp-serve
 │ 4. checks the Analyzer's citations, stores the        │             │ config     │ (container, library
 │    record beside the flight                           │             └────────────┘  mounted read-only)
 │                                                       │   reports   ┌────────────┐
 │                                                       ├────────────▶│ analyzer   │
 │                                                       │◀────────────┤            │
 └──────────────────────────────────────────────────────┘ AnalysisReport └──────────┘
```

- **Specialists** (`power`, `vibration`, `motors`, `control`, `estimation`, `pilot`, `system`,
  `config`) each see one group of telemetry and answer with a `GroupReport`
  ([schemas/group_report.schema.json](schemas/group_report.schema.json)).
- **The Analyzer** sees their reports only. Its task is "Analyse telemetry of the flight." and
  nothing about what the problem might be. It answers with an `AnalysisReport`
  ([schemas/analysis_report.schema.json](schemas/analysis_report.schema.json)): the problem,
  how it shows, the root cause, whether the previous recommendation worked, and a new
  recommendation.
- **Every statement has citations**: the fragments of the log it rests on (a metric with its
  span and its lowest and highest value there, an event, or a parameter). ZipFlight reads each
  one back from the log and marks it confirmed or not, so a number a model made up shows as such.

What each group covers, with its metrics and limits, is in
[`crates/zf-store/src/analysis/groups.rs`](../crates/zf-store/src/analysis/groups.rs).

## Setting up

You need [aiSlang](https://aislang.org) (`aislang` on the PATH), Docker, and an Anthropic API key.

```sh
cd analysis
./stack.sh image           # the telemetry server's image, from your zf (builds it if needed)
echo 'ANTHROPIC_API_KEY=<your key>' > .env    # read by the stack only; not committed
./stack.sh up              # the LiteLLM proxy on port 4000, with the reply limit set
./stack.sh check ~/ZipFlight <flight id>
```

Then, in the app: open a flight in Replay and choose **Analysis → Analyse this flight**. Or:

```sh
zf analyze --library ~/ZipFlight <flight id>          # run and print the report
zf analyze --library ~/ZipFlight <flight id> --show   # the stored report again
zf analyze --library ~/ZipFlight <flight id> --requests   # what each agent would be sent
zf analyze --library ~/ZipFlight <flight id> --stand-in   # the whole path without a model
```

A run takes a few minutes and costs roughly 0.2 to 0.5 USD with the models in
`flight_analysis.ais`. The result is stored as
`<library>/flights/<year>/<flight id>/analysis/<time>.json`.

Things to know:

- **Docker reads two things as root**: the stack's configuration (in `.stack/` here, a copy of
  the project that `./stack.sh up` makes) and the flight library, which the telemetry server
  gets as a read-only mount. On a network share root usually counts as "others", so every
  folder down to them must let others pass (`chmod o+x`), or Docker fails with "error while
  creating mount source path ... permission denied". `./stack.sh up` names the folders that
  do not; `./stack.sh check` tries the library mount. `ZF_ANALYSIS_STACK` puts the stack's
  files elsewhere.
- **One stack per machine.** aiSlang's LiteLLM proxy takes port 4000, and its model names are
  this project's. If another aiSlang project's stack is up, stop it first (`aislang destroy .`
  there), or the agents here get "model not found". `AISLANG_LITELLM_URL` points ZipFlight at a
  proxy elsewhere.
- **Rebuild the image after updating ZipFlight** (`./stack.sh image`): the agents' tools are the
  `zf` inside it.
- **Where the app looks.** Settings → Flight analysis shows the agents' folder and the
  `aislang` program in use, lets you choose either, and lists what an analysis still needs.
  Built from source, the app uses this folder; an installed app has no source beside it, so
  choose this folder there once (or set `ZF_ANALYSIS_DIR`). The `aislang` program is taken
  from `ZF_AISLANG`, else the one chosen, else the `PATH`, `~/.cargo/bin` or `~/.local/bin`:
  an app started from the desktop does not get a terminal's `PATH`.
- **Which aiSlang.** Agents are run through the MCP server of `aislang` (`aislang mcp-serve`):
  with its `aislang_run_pipeline` tool, or with `aislang_chat_turn` on versions that do not
  have that one yet. A version with neither is reported in Settings and by `zf analyze --check`
  before anything is started.
- **`./library`** is a link to the flight library, which the project mounts into the telemetry
  server. ZipFlight sets it before each run.
- **Your telemetry goes to the model provider.** The digests and whatever the agents fetch
  hold flight data, including positions if an agent asks for them. See
  [PRIVACY.md](../PRIVACY.md).

## Changing it

- **Models and budget**: `flight_analysis.ais`. Then `./stack.sh up`.
- **What a specialist looks for**: `prompts/src/groups/<group>.md`, then `./stack.sh prompts`.
  `prompts/*.md` are generated: each carries the full reply schema, because the runtime does
  not enforce one.
- **A group's metrics and limits, or a new group**: `groups.rs`, plus an agent in
  `flight_analysis.ais` and a guide in `prompts/src/groups/`. The agent's label is the
  group's id.
- **The reply shapes**: `schemas/`, and the matching types in
  `crates/zf-store/src/analysis/report.rs`.

## How aiSlang is used, and what it does not do

- One agent turn is one `aislang_run_pipeline` call over `aislang mcp-serve --stdio` with the
  agent's label. The language has pipelines, loops and branches; none gathers parallel
  results, so the fan-out to the specialists and the fan-in to the Analyzer are ZipFlight's.
- The runtime does not enforce a reply schema: the prompts carry it, ZipFlight validates the
  reply and asks once more if it does not fit.
- The runtime sends no `max_tokens`: `tools/litellm_max_tokens.py` sets it in the generated
  LiteLLM configuration (`./stack.sh up` runs it).
- An agent may use its tools for at most 8 rounds; the prompts keep it to six.
- **Batch API.** The runtime calls the provider through LiteLLM's chat endpoint, one request
  at a time; there is no way to send an agent's turn through Anthropic's Message Batches API
  (half the price, results within a day, usually within an hour). A turn with tool calls
  would also need one batch per round. It would fit a variant in which the specialists get
  the digest only and use no tools: two batches, specialists then Analyzer. That needs either
  batch support in aiSlang or a direct client beside it; it is not built.
