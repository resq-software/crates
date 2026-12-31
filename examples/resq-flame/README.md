<!--
  Copyright 2026 ResQ Systems, Inc.

  Licensed under the Apache License, Version 2.0 (the "License");
  you may not use this file except in compliance with the License.
  You may obtain a copy of the License at

      http://www.apache.org/licenses/LICENSE-2.0

  Unless required by applicable law or agreed to in writing, software
  distributed under the License is distributed on an "AS IS" BASIS,
  WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
  See the License for the specific language governing permissions and
  limitations under the License.
-->

# resq-flame Examples

CPU flame graph profiler that generates interactive SVG visualizations.

## Demo: CPU-Intensive Python Workload

[`cpu_burner.py`](cpu_burner.py) runs four distinct computation patterns that create clear, recognizable shapes in a flame graph:

| Function | Pattern | What it looks like in the flame graph |
|----------|---------|--------------------------------------|
| `fibonacci(28)` | Recursive | Deep, narrow stacks (many nested calls) |
| `matrix_multiply(50)` | Triple nested loop | Wide, shallow bars (hot inner loop) |
| `sorting_workload(50000)` | Comparison sort | Medium-depth timsort internals |
| `hashing_workload(10000)` | SHA-256 iterations | Narrow tower of crypto calls |

### Run it

```bash
# Terminal 1: Start the workload (runs until Ctrl+C)
python3 examples/resq-flame/cpu_burner.py
```

The script prints its PID and throughput stats. Use one of these methods to profile it:

**Method A: py-spy (recommended for Python)**

```bash
# Install py-spy
pip install py-spy

# Terminal 2: Record a flame graph
sudo py-spy record -o flamegraph.svg --pid $(pgrep -f cpu_burner) --duration 10

# Open the SVG
open flamegraph.svg    # macOS
xdg-open flamegraph.svg  # Linux
```

**Method B: resq-flame TUI**

```bash
# Launch the TUI, highlight a target, press Enter to profile it.
cargo run -p resq-flame
```

The **`Node.js/Bun service`** target is the implemented engine — selecting it runs the
same profile as Method C. The `rust` / `python` / `perf` targets are not wired
up yet and exit with a clear "not yet implemented" message rather than pretending
to succeed.

**Method C: resq-flame `node` subcommand (profiles a Node.js or Bun service)**

`resq-flame node` POSTs to the service's `/admin/cpu-profile`, folds the returned
V8 CPU profile into stack-collapse format, and writes an interactive SVG. It needs
a credential and a service under load during the sampling window.

```bash
# The command needs a credential: a Bearer JWT *or* an x-api-key.
export RESQ_TOKEN="<a valid bearer JWT>"      # preferred
# export RESQ_API_KEY="<an x-api-key>"        # alternative

# With the service running, send traffic to it from another terminal, then:
cargo run -p resq-flame -- node --url http://localhost:5000 --duration 5000 --open
```

Without `RESQ_TOKEN` or `RESQ_API_KEY` the command exits with
`no credentials — set RESQ_TOKEN (a Bearer JWT) or RESQ_API_KEY (an x-api-key)`.
If the service is idle during the window the profile has no samples and the command
tells you to generate load and retry — it never writes an empty flame graph.

### What you'll see in the flame graph

An interactive SVG where:
- **X-axis** = proportion of CPU time (wider = more CPU)
- **Y-axis** = call stack depth (deeper = more nesting)
- **Click** to zoom into any stack frame
- **Hover** for exact percentages

Look for:
- `fibonacci` — tall narrow tower on one side (recursive depth)
- `matrix_multiply` — wide band in the middle (inner loop dominates)
- `sorting_workload` — medium blocks from Python's timsort
- `hashing_workload` — narrow column of `hashlib` calls

### Before & After optimization example

```bash
# 1. Profile the original workload
sudo py-spy record -o before.svg --pid $(pgrep -f cpu_burner) --duration 10

# 2. Edit cpu_burner.py: change fibonacci(28) to fibonacci(20)
# 3. Restart cpu_burner.py

# 4. Profile again
sudo py-spy record -o after.svg --pid $(pgrep -f cpu_burner) --duration 10

# 5. Compare: fibonacci's bar should be dramatically smaller
open before.svg after.svg
```
