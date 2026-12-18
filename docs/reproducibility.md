# Reproducing a benchmark

There are two ways to repeat a result:

- **Check the scores.** Run `addrbench report` on the saved answers. This works offline and keeps the original timings.
- **Measure again.** Send the same addresses to the same build of the geocoder. Response times will vary a little.

## Check the scores

Point `--data` at the original data folder and write to a new one. For the [demo](usage.md#try-the-bundled-demo), that is:

```sh
addrbench --data "$HOME/.local/share/addrbench-demo" report \
  --name demo --system nominatim --out "$(mktemp -d)"
```

Use the same version of addrbench, since scoring rules can change. You need the saved answers: a report alone isn't enough.

## Measure again

### 1. Find the original commands

They are listed in `report.txt`, and in `report.json`:

```sh
jq -r '.commands[]' report.json
```

Each one includes the settings that were used, even those left at their defaults. `report.html` shortens them, so use one of the other two files. Read them before running anything, as the list can include earlier attempts.

### 2. Match the setup

- **Data:** use the same `--snapshot` and `--seed`. If the source replaces old releases, you need the original download, passed with `--from`.
- **Batch:** keep the same batch name. `batch_sha256` in the two `run.toml` files should match.
- **Geocoder:** use the same build, map data and adapter. A URL doesn't tell you what was running behind it, so check the run's label and the disclosure file.
- **Speed tests:** use the same rates, duration, warm-up, runs, `--max-inflight` and `--vcpus`, on a similar machine with little else running.

### 3. Run it in a new data folder

This protects the original results. Here is the demo again, with its mock server still running on port 18080:

```sh
(
  set -e
  export ADDRBENCH_DATA="$(mktemp -d)"
  echo "$ADDRBENCH_DATA"

  addrbench sample atp --from sources/atp/fixture.zip \
    --snapshot 2000-01-01-00-00-00 --name demo --size 200 --seed 1 \
    --max-source-share 0.5 --max-country-share 1 --max-per-address 1
  addrbench run nominatim --base-url http://127.0.0.1:18080 --name demo \
    --forms line,made-up-number --concurrency 8
  addrbench speed nominatim --base-url http://127.0.0.1:18080 --name demo \
    --form line --rates 10,25 --runs 3 --duration 5 --warmup 2 \
    --max-inflight 32 --vcpus 4
  addrbench report --name demo --system nominatim
)
```

## What to keep

To let someone else repeat your benchmark, share the [exported results](usage.md#share-results), your disclosure file, any custom adapter, and the addrbench version. If you built addrbench yourself, note the Git commit.
