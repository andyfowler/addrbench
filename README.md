<p align="center">
  <img src="docs/img/logo.svg" width="70" height="84" alt="">
</p>

<h1 align="center">addrbench</h1>

<p align="center">
  <a href="https://andyfowler.github.io/addrbench-results/"><b>Results</b></a> •
  <a href="#install">Install</a> •
  <a href="#quick-start-the-standard-benchmark">Quick start</a> •
  <a href="#data-sources">Data sources</a> •
  <a href="#address-input-formats">Input formats</a> •
  <a href="#other-options">Options</a> •
  <a href="docs/adapters.md">Add a geocoder</a> •
  <a href="#learn-more">Docs</a>
</p>

`addrbench` is a benchmark tool for geocoders.

It loads open data sources that **represent how humans genuinely write addresses**, and uses them to test the parsing, precision and speed of open-source and closed geocoders.

<p align="center">
  <a href="docs/img/report.png"><img src="docs/img/report.png" width="640" alt="A report on Nominatim: for each of seven data sources, the share of addresses found within 100 m or matched to a house, and the share with no answer"></a>
</p>

<h3 align="center"><a href="https://andyfowler.github.io/addrbench-results/">See and submit benchmark results →</a></h3>

`addrbench` can run against multiple geocoders or multiple data builds in one geocoder, saving results as it goes. You can then compare runs and rebuild reports, without a database or another round of requests.

Built-in adapters support [Nominatim](https://nominatim.org/), [OpenGeocoding](https://github.com/Mokto/opengeocoding), [Pelias](https://pelias.io/), [Photon](https://github.com/komoot/photon), [Tachyon](https://github.com/marselnenaj/tachyon), and the [US Census geocoder](https://geocoding.geo.census.gov/geocoder/). You can add a custom adapter without Rust code -- see [adapter documentation](docs/adapters.md).

## Install

On Linux or Mac:

```sh
curl -LsSf https://github.com/andyfowler/addrbench/releases/latest/download/addrbench-installer.sh | sh
```

Or with Cargo, which needs stable Rust and a C compiler:

```sh
cargo install --locked addrbench
```

To build from a checkout, see [Compiling](#compiling).

## How it works

A benchmark takes three steps:

1. **`sample`** downloads a data source and draws a batch of addresses from it.
2. **`run`** sends each address to a geocoder and saves its answers.
3. **`report`** scores the saved answers and writes `report.html`, `report.txt` and `report.json`.

Each address batch stays the same once it’s been sampled, so each geocoder you run against it answers the same addresses. The examples below use a Nominatim server at `http://localhost:8080`; change the URL to your own. Each run is labelled with its geocoder's name. To benchmark more than one build of a geocoder, give each run a `--label`, such as `--label nominatim-build-3`.

To try addrbench without a geocoder or a large download, use [the bundled mock demo](docs/usage.md#try-the-bundled-demo).

## Quick start: the standard benchmark

The standard benchmark is 50,000 addresses from each of the seven [data sources](#data-sources), 350,000 in all. Allow about 22 GB for the downloads.

Note that more than 350,000 addresses will be sent to the geocoder, because `addrbench` will also test for fake street numbers, generated from real addresses.

```sh
addrbench sample all
addrbench run nominatim --base-url http://localhost:8080
addrbench report
```

`run` and `report` use these seven batches unless you choose others with `--name`.

## Quick start: one source

For a quick run, just sample from one source. This takes 1,000 US addresses from All The Places, which still downloads its full archive (several GB).

```sh
addrbench sample atp --country US --size 1000
addrbench run nominatim --base-url http://localhost:8080 --name atp-us-1k
addrbench report --name atp-us-1k
```

`sample` prints the name of the batch it made, here `atp-us-1k`. `--name` picks that batch in the commands that follow.

## After a run

- `report` prints the paths of the files it wrote. Open `report.html` to see the scores and the addresses each geocoder missed, as [shown below](#whats-in-a-report).
- If a run stops part way, repeat the same `run` command to carry on.
- By default addrbench also sends some addresses with made-up house numbers, to see whether a geocoder invents a match. Add `--forms line` to send only the real addresses.

### What's in a report

| By country | Failed addresses | Speed |
| :---: | :---: | :---: |
| [<img src="docs/img/report-by-country-thumb.png" width="270" alt="World map and table of the share of addresses found within 100 m in each country">](docs/img/report-by-country.png) | [<img src="docs/img/report-failed-addresses-thumb.png" width="270" alt="List of failed addresses, with the problem and the place returned for each">](docs/img/report-failed-addresses.png) | [<img src="docs/img/report-speed-thumb.png" width="270" alt="Response times of five geocoders at p50, p90 and p99">](docs/img/report-speed.png) |

See https://andyfowler.github.io/addrbench-results/ for published reports, and submit your own with a pull request.

## Comparing multiple runs

Run another geocoder on the same sample of addresses then compare the two.

You may want to compare different geocoders, or two different builds of the same geocoder. One might say this is useful for "hill climbing".

```sh
# Compare two benchmarks
addrbench run nominatim --base-url http://localhost:8080 --name atp-us-1k
addrbench run pelias --base-url http://localhost:4000 --name atp-us-1k
addrbench compare nominatim pelias --name atp-us-1k

# Add another build of a geocoder under its own label, then compare the two builds
addrbench run pelias --base-url http://localhost:4000 --name atp-us-1k --label pelias-v2
addrbench compare pelias pelias-v2 --name atp-us-1k

# Generate a final report of all runs
addrbench report --name atp-us-1k
```

## Data sources

`addrbench sample all` draws a batch of 50,000 addresses from each of seven sources. The choice is random but repeatable: the same seed and the same release of the data always give the same addresses.

The default seed is 1. To draw a different set, pass another number. `--force` replaces the batches you already have:

```sh
addrbench sample all --seed 2 --force
```

Every source samples addresses with the same rules:

- Each address appears only once.
- In the worldwide sources, no country supplies more than 5% of a batch, unless you choose countries with `--country`.
- Where a source has groups (an All The Places brand, an OpenAlex institution), no group supplies more than 1%. In other words, you won't get 5% of your addresses from the same McDonald's locator in All The Places.

Each example below is the one-line text addrbench sends to the geocoder. We've chosen these sources because they largely represent addresses that a human hand-typed, not extracted from a map database.

| Source | What it is | Download | How addrbench processes it | Example |
| --- | --- | --- | --- | --- |
| `atp` | [All The Places](https://www.alltheplaces.xyz/): global shop and office locations scraped from company websites, using the site's published coordinates | 3.2 GB | Uses named locations that have a street address | `Eschenauer Straße 5, Vellberg, 74541` |
| `fsq` | [Foursquare Open Source Places](https://opensource.foursquare.com/os-places/): global venues, using Foursquare's coordinates | 4.6 GB | Uses open places with a numbered street address; drops PO boxes | `Calle Cerezos 923, Metepec, Estado de México 52175` |
| `lei` | [GLEIF's register of legal entities](https://www.gleif.org/en/lei-data/gleif-golden-copy): company headquarters, worldwide | 0.5 GB | Uses active entities; drops care-of lines, PO boxes, funds and sole proprietors | `VIA XX SETTEMBRE 47, FERRARA, FE 44121` |
| `openalex` | Worldwide addresses that authors use in the affiliation lines of scholarly papers from [OpenAlex](https://openalex.org/) | 6.7 GB | Pattern matching cuts the address out of the text. Old addresses are dropped (former countries, old German postcodes), as are PO boxes. | `4-1-1 Hiyoshi, Kohoku-ku, Yokohama, Kanagawa 223-8526, Japan` |
| `uspto` | Owners' addresses on [US trademark filings](https://huggingface.co/datasets/illeatmyhat/uspto-trademarks), worldwide, from companies and individuals | 1.5 GB | Uses filings from 2000 onward. Drops PO boxes and care-of lines. | `Leuschnerstrasse 41-47, Stuttgart, 70176` |
| `uls` | Mailing addresses of [FCC amateur-radio licensees](https://opendata.fcc.gov/Wireless/FCC-Universal-Licensing-System-ULS-/x28i-i4z4) (US only) | 0.2 GB | Uses active licenses; drops PO boxes, including rural-route and military ones. Addresses are not published in reports. | Not shown |
| `ppp` | US borrowers of [Paycheck Protection Program loans](https://data.sba.gov/dataset/ppp-foia) | 5.2 GB | Drops PO boxes, including rural-route and military ones. Addresses are not published in reports. | Not shown |

Only `atp` and `fsq` include a geocoded location with addresses; the other sources benchmark geocoders by response precision and by how their answers agree. See the larger [data sources documentation](docs/sources.md) for licenses, counts, etc.

## Address input formats

Geocoders often accept input either as a single unstructured string, or pre-tokenized into street, region, etc. By default, `addrbench` tests geocoders with a single string input, without specifying an explicit country. Some data sources (`openalex`) usually include the country in their string. Others (`uspto`) do not. We consider this a meaningful test of a geocoder's ability to infer country.

You can use parameters to control the text sent to the geocoder.

```
--forms line                  # sends each address as a single string
--forms line-nopostcode       # sends the same string without its postcode
--forms fielded               # sends each address as separate street, city, region, postcode and country fields
--forms line,fielded          # sends each address twice, once as a single string and once as separate fields
--forms line,made-up-number   # the default: sends each address as a single string, then 10% of them again with a made-up house number (the real number + 100,000)
--country-hint                # also sends the country as a parameter alongside the single string, for geocoders that accept it
```

`uls` and `ppp` addresses are never sent with made-up house numbers.

## Other options

Run `addrbench --help` for all commands or `addrbench run --help` for options. Other notable controls include:

- **Trial run:** `run --rows 100` sends only the first 100 addresses of each batch. Run it again without `--rows` to send the rest.
- **Parallelization:** `run --concurrency 16` keeps 16 requests in flight at once. The default is 8, or 4 for the US Census geocoder.
- **Countries:** `sample atp --country US,CA` draws only from those countries. This works with one source at a time, not with `sample all`.
- **Storage location:** `--data DIR`, or the `ADDRBENCH_DATA` environment variable, sets where downloads, batches and results are kept. The default is `~/.local/share/addrbench`.
- **Speed testing:** `addrbench speed` raises the request rate in steps until the geocoder can't keep up. Only use it on servers you have permission to load. See [Measure speed](docs/usage.md#measure-speed).

```sh
addrbench run nominatim --base-url http://localhost:8080 --name atp-us-1k \
  --rows 100 --concurrency 16
```

## Compiling

Install stable Rust and a C compiler. From the repository root, run

```sh
cargo install --path . --locked
addrbench adapter list
```

## Plans for expansion

- Benchmarking `/autocomplete` type endpoints
- Benchmarking and comparing address parsers, e.g. `libpostal`

## Learn more

- [Run the full benchmark, compare builds, or test speed](docs/usage.md)
- [Learn about the data sources](docs/sources.md)
- [Understand accuracy, agreement and speed](docs/methodology.md)
- [Look up fields in the report and comparison files](docs/report-schema.md)
- [Add a geocoder](docs/adapters.md)
- [Reproduce a benchmark](docs/reproducibility.md)

## License

[MIT](LICENSE) covers the code. [Data sources](docs/sources.md) have their own terms.

## Acknowledgements

`addrbench` depends on people who organize address data and share it openly. Thank you to:

- [All The Places](https://www.alltheplaces.xyz/) and its contributors, who maintain thousands of scrapers and publish fresh results every week, and [OpenAddresses](https://openaddresses.io/), which hosts the downloads
- [Foursquare](https://opensource.foursquare.com/os-places/) (RIP), for releasing Open Source Places, and [Fused](https://source.coop/fused/fsq-os-places), who archived a copy
- [GLEIF](https://www.gleif.org/en/lei-data/gleif-golden-copy), for the global register of legal entities
- [OpenAlex](https://openalex.org/), for its open index of scholarly work, and [cometadata](https://huggingface.co/datasets/cometadata/20250727-unique-openalex-affiliations-w-ror-ids), for the list of unique affiliations
- The US Patent and Trademark Office, for its trademark records, and [illeatmyhat](https://huggingface.co/datasets/illeatmyhat/uspto-trademarks), for converting them to Parquet
- The [FCC](https://opendata.fcc.gov/Wireless/FCC-Universal-Licensing-System-ULS-/x28i-i4z4), for its amateur radio license records
- The [U.S. Small Business Administration](https://data.sba.gov/dataset/ppp-foia), for the Paycheck Protection Program FOIA dataset
- [Natural Earth](https://www.naturalearthdata.com/), for the map shapes in generated reports

`addrbench` is written in Rust and leans on [arrow-rs](https://github.com/apache/arrow-rs) to read Parquet, [Tokio](https://tokio.rs/) and [reqwest](https://github.com/seanmonstar/reqwest) to send requests, [HdrHistogram](https://github.com/HdrHistogram/HdrHistogram_rust) to measure latency, and [clap](https://github.com/clap-rs/clap) and [Serde](https://serde.rs/) for the command line and file formats. The speed test's fixed-rate approach comes from [wrk2](https://github.com/giltene/wrk2).

And of course, thanks to the developers of the geocoders themselves. Our aim is to give all of them a yardstick by which to improve. None of these projects or organizations endorse `addrbench`.
