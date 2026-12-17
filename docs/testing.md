# Testing

```sh
cargo test -- --test-threads=2                 # tests without live providers
cargo test e2e -- --ignored --test-threads=1   # real Claude and Codex; spends a few cheap tokens
cargo build --release
usertest/run.sh <out-dir>                      # scripted user builds a todo app through the UI, then relaunches
usertest/run-all.sh <out-dir>                  # ut*.txt scenarios: swarm, failed worker, quit mid-swarm, same file, output flood, steering
LEO_BIN=/path/to/leo-code usertest/run.sh <out-dir>   # test another binary
bench/run.sh                                   # MCP result-share benchmark; writes bench/results.csv
```

The user tests launch the release build with `LEO_SCRIPT`, which feeds real keyboard and pointer events into the window. Each scenario gets a fresh repository and data folder. They use real providers and write a per-step report with screenshots. The todo-app test checks for surviving agent processes after each quit. `bench/run.sh` also calls the real `claude` CLI.

## Build flags

```sh
cargo build                                    # debug build
cargo build --release                          # measurements only
LEO_DATA_DIR=/tmp/leo-dev cargo run            # override data directory
LEO_T0=<ns since epoch>                        # log first-frame time
LEO_SHOT=out.ppm                               # in-process screenshot
LEO_SIZE=1440x900                              # set window size
LEO_NO_UPDATE=1                                # disable update checks
```
