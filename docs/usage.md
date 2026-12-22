# Using addrbench

[Install addrbench](../README.md#install) first. Two words come up throughout:

- A **batch** is a saved set of addresses from one data source.
- A **run** is one geocoder's answers to a batch.

Use the same batch for every geocoder, so they all answer the same addresses.

## Try the bundled demo

The demo needs no geocoder and no download. It uses a small sample of All The Places and a mock server that makes up its answers, so the scores mean nothing.

From the repository root, create a batch and start the mock server:

```sh
demo="$HOME/.local/share/addrbench-demo"
addrbench --data "$demo" sample atp --from sources/atp/fixture.zip \
  --snapshot 2000-01-01-00-00-00 --name demo --size 200 \
  --max-source-share 0.5 --max-country-share 1
addrbench --data "$demo" mock --name demo --port 18080
```

In a second terminal, run the benchmark:

```sh
demo="$HOME/.local/share/addrbench-demo"
addrbench --data "$demo" run nominatim --base-url http://127.0.0.1:18080 --name demo
addrbench --data "$demo" report --name demo
```

Open `~/.local/share/addrbench-demo/reports/demo/report.html`, and stop the mock server with Ctrl-C.

The mock answers 177 of the 200 addresses, 144 of them within 100 m. The report shows this in two ways: 72% of all addresses (144 of 200), and 81.4% of answered addresses (144 of 177). Use the first to compare geocoders, because it counts the misses. See [Accuracy](methodology.md#accuracy) for the other figures.

## Choose the addresses

The [data sources](sources.md) page describes all seven sources. `sample` downloads what it needs, then picks the batch:

```sh
addrbench sample atp --country US,CA --size 5000 --seed 42 --name north-america
addrbench batches
```

`--size` sets the size of the batch, not the download. `--name` sets the batch's name, and the other commands take the same `--name` to use it. Without it, the name is made from the source, countries and size, such as `atp-us-ca-5k`. `addrbench batches` lists the batches you have.

**`uls` and `ppp` can contain home addresses.** Only send them to a server you trust.

## Run the full benchmark

```sh
addrbench sample all
addrbench run nominatim --base-url http://localhost:8080
addrbench report
```

This uses up to 350,000 addresses and about 22 GB of downloads. Repeat the `run` command for each geocoder.

`addrbench adapter list` shows the geocoders that are built in. For any other, [write an adapter](adapters.md) and give `run` the path of the file in place of the geocoder's name.

| Option for `run` | What it does |
| --- | --- |
| `--label nominatim-new` | Labels the run. Without it, a run is labelled with its geocoder's name. Give each build of a geocoder its own label to keep their results side by side. |
| `--rows 100` | Sends only the first 100 addresses of each batch. A good first test. |
| `--concurrency 4` | Sends four requests at a time. |
| `--forms line` | Sends only the real addresses, without the made-up house numbers. |
| `--forms line,fielded,line-nopostcode` | Compares different ways of writing the same address. |
| `--country-hint` | Also tells the geocoder which country each address is in. |
| `--disclosure FILE` | Adds your notes about the server and its data to the report. Start from the [template](disclosure.toml). |

If a run stops, repeat the same command to carry on. If you've changed the geocoder or its data, give the run a new `--label` instead. **`--fresh` deletes the previous answers.**

## Compare two builds

Give the second build its own `--label`. This uses the batch from the [quick start](../README.md#quick-start-one-source):

```sh
addrbench run nominatim --base-url http://localhost:8080 --name atp-us-1k
addrbench run nominatim --base-url http://localhost:8081 --name atp-us-1k --label nominatim-new
addrbench compare nominatim nominatim-new --name atp-us-1k
```

`compare` takes the labels of any two runs on the batch, so it compares two different geocoders the same way. If you mistype a label, it lists the runs that exist.

`compare` prints the folder it wrote to:

- `compare.txt` shows what each metric gained and lost. Twelve gains and five losses in `house_within_100m` mean seven more addresses found.
- `regressed.jsonl` lists the addresses that got worse. Start here.
- `improved.jsonl` lists the addresses that got better.
- `changes.jsonl` lists every answer that changed.

You can also compare two forms of the same address. Add the second form to a run, then compare the run with itself:

```sh
addrbench run nominatim --base-url http://localhost:8081 --name atp-us-1k --label nominatim-new \
  --forms fielded
addrbench compare nominatim-new nominatim-new --name atp-us-1k --candidate-form fielded
```

## Measure speed

Only test servers you have permission to load. Start with low rates:

```sh
addrbench speed nominatim --base-url http://localhost:8080 --name atp-us-1k \
  --rates 10,25,50 --duration 10 --warmup 5 --runs 3
addrbench report --name atp-us-1k
```

Without those options, the test starts at 100 requests a second and can climb to 20,000. [Speed](methodology.md#speed) explains how it is scored.

| Option for `speed` | What it does |
| --- | --- |
| `--runs 3` | Repeats each rate and uses the middle result. Use an odd number. |
| `--max-inflight` | Limits how many requests can be waiting at once (default 4,096). Any beyond that are dropped and count as failures. |
| `--vcpus` | The number of vCPUs the geocoder has, used to work out the rate per vCPU. Defaults to the machine running addrbench. |

## Find your files

Everything is stored in `~/.local/share/addrbench`, or in `$XDG_DATA_HOME/addrbench` if that is set. To use another folder, pass `--data DIR` or set `ADDRBENCH_DATA`.

| Folder | Contents |
| --- | --- |
| `downloads/` | The original data |
| `batches/<batch>/` | The addresses, and how they were chosen |
| `runs/<batch>/<label>/` | Answers, failed requests, misses and speed results |
| `reports/<batch>/` | Reports and comparisons |

`perf.jsonl` records how long addrbench itself took. If you move `report.html`, keep the `misses/` folder with it. The page also has the text report in its HTML, so AI agents and other tools can read it without a browser.

## Share results

```sh
addrbench export --name atp-us-1k --system nominatim --out ./results
```

This writes a folder with the batch, the answers and a report. Nothing is uploaded. For `uls` and `ppp`, it leaves out addresses and coordinates, but includes record IDs and hashes that can be matched to the original download.

Before publishing:

- Check the report for private URLs, file paths and machine notes.
- Don't share the data folder itself. `failures.jsonl` contains full requests and responses.
- Runs made with your own adapter file are treated as private. `export` leaves them out, on every batch, unless you pass `--include-private`.
