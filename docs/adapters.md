# Adding a geocoder

To add a geocoder, you write one TOML file that describes how to call it and how to read its answers. You don't need to write any Rust.

```text
adapters/<name>/
  adapter.toml                    how to send a request and read the answer
  fixture/<case>.response.json    a real response from the geocoder
  fixture/<case>.expected.json    what addrbench should read from it
```

To try your adapter without adding it to addrbench, pass the file directly:

```sh
addrbench run path/to/adapter.toml --base-url http://localhost:8080 --name atp-us-1k
```

The run is labelled with the `name` in the file, so pick one that isn't already built in. Add `--label` to use another label. Results from your own adapter file are treated as private and [left out of exports](usage.md#share-results) by default.

## The adapter file

`adapters/nominatim/adapter.toml` is a complete example. These are the main parts:

```toml
name      = "mygeocoder"
countries = ["US"]              # countries it covers; [] means worldwide
hosting   = "self"              # or "remote" for a public service, which is never speed tested
key_env   = "MYGEOCODER_KEY"    # optional: environment variable with an API key, used as {key}

[geocode]
results     = "features"        # where the list of results is; "$" means the whole response
lat         = "geometry.coordinates[1]"
lon         = "geometry.coordinates[0]"
label       = "properties.label"
housenumber = "properties.housenumber"
country     = "properties.country_code"
raw         = ["properties.layer"]  # optional: extra fields to save with each answer
levels = [                      # the first rule that matches is used
  { level = "interpolated", when = { "properties.layer" = "address", "properties.match_type" = "interpolated" } },
  { level = "address",      when = { "properties.layer" = "address" } },
  { level = "street",       when = { "properties.layer" = "street" } },
]
level_default   = "unknown"
no_match_status = [404]         # HTTP statuses that mean "nothing found", not an error

[geocode.line]                  # one-line addresses
url   = "{base}/search"
query = { q = "{line}", key = "{key}" }

[geocode.fielded]               # separate fields; leave out if not supported
url   = "{base}/search/structured"
query = { street = "{street}", city = "{city}", region = "{region}", postcode = "{postcode}", country = "{country}" }

[limits]
concurrency = 8                 # requests at once
timeout_s   = 30
rate        = 10                # optional: most requests per second
```

Paths use dots, with `[n]` for a position in a list. They start from the individual result.

### Building the request

Use these placeholders in `url`, `query`, `headers` and `body`:

| Placeholder | Value |
| --- | --- |
| `{base}` | The `--base-url` |
| `{line}` | The whole address on one line |
| `{street}` | House number and street |
| `{housenumber}`, `{street_name}` | The same, split in two. If the number can't be found, `{street_name}` holds the whole street. |
| `{unit}`, `{city}`, `{region}`, `{postcode}` | The other address fields |
| `{country}`, `{country_lower}` | Two-letter country code, in upper or lower case |
| `{key}` | The API key |

Parameters and headers that end up empty are left out. For a POST request, set `method = "POST"` and give a JSON `body`.

In one-line requests, the country is empty unless the user passes `--country-hint`. If your geocoder has a country parameter, include it in `[geocode.line]` so that option works.

### Describing precision

`levels` maps the geocoder's own result types to addrbench's scale, from most to least precise: `address`, `parcel`, `interpolated`, `street`, `locality`, `postcode`, `region`, `country`, `unknown`.

Use `address` only when the geocoder says it has that exact address, and `interpolated` when it estimated the position from a range of numbers.

All the conditions in a `when` must match. A condition can be:

- text, ignoring case: `"address"`
- any of several values: `["house", "building"]`
- any value at all: `"*"`
- a number or range: `">=30"`, `"<=27"`, `"26..27"`

### House numbers and countries

Set `housenumber` so addrbench can check that the geocoder returned the number it was asked for. If the number only appears at the start of the label, use `housenumber_in_label = true` instead. Without either, no number is checked, and any house in the right country counts as a house match.

Set `country` to the result's two- or three-letter country code, so addrbench can spot answers in the wrong country. If you leave it out, addrbench tries a few common locations.

### Errors

An empty list of results counts as "no match", as does any status in `no_match_status`. If the geocoder answers with a single result object rather than a list, point `results` at that object (`"$"` for the whole response): it counts as one result, and an empty object (`{}`) as "no match". Any other status outside the 200s is an HTTP error. A response addrbench can't read is a parse error, which usually means the adapter needs fixing.

## Test it

Save at least two real responses: one match and one "no match". Use an address from any source except `uls` or `ppp`, which can contain home addresses.

For each response, write the answer you expect:

```json
{"outcome": "match", "level": "address", "lat": 44.9774312, "lon": -93.2651413, "label": "..."}
```

Fields you leave out must be missing from the answer too. For a response with a status other than 200, add `"status": 404`.

Then check the adapter. This works offline, and must pass before an adapter can be merged:

```sh
addrbench adapter check path/to/adapter.toml
```

If you edit the adapter after a run, give the next run a new `--label`. addrbench won't add to a run made with a different version of the file.

## Geocoders without an HTTP API

- **Use a program.** Replace `[geocode]` with a `[command]` section whose `argv` starts your program. In `argv`, `{dir}` is the adapter's folder. It reads one JSON request per line (`id`, `form`, `line`, `street`, `unit`, `city`, `region`, `postcode`, `country`) and writes one JSON answer per line: `{"outcome":"match","lat":44.97,"lon":-93.26,"level":"address","label":"..."}`. It can include `country` too.
- **Bring your own answers.** Write them to `runs/<batch>/<label>/answers.jsonl`, one per line, in the format defined in `src/answer.rs`. `addrbench report` scores them like any other run.
