# Report files

`addrbench report` writes `report.json`, and builds `report.txt` and `report.html` from it. Use the JSON file to make your own charts or tables. This page lists its fields. [How addrbench measures](methodology.md) explains what the figures mean.

The current format is schema 4. The number goes up when a field is removed or changes meaning, but not when one is added.

- Shares are fractions: `0.931` means 93.1%.
- Distances are in metres and times in milliseconds, unless the name says otherwise.
- `null` means there was nothing to measure, or fewer than 20 addresses to measure it on.
- Addresses from `uls` and `ppp` never appear, only counts.

## Top level

| Field | Contents |
| --- | --- |
| `schema`, `tool`, `run` | Schema version, addrbench version, and the report's date |
| `commands` | The commands that produced the results |
| `machine` | CPU, memory, operating system, load, and your notes |
| `batches[]` | Each batch: its source, size and rules |
| `systems[]` | Each geocoder: version, countries covered, adapter, and your disclosure file (`declared`) |
| `accuracy[]` | Scores per batch, geocoder and form |
| `by_country[]` | Scores per country, for countries with at least 20 addresses |
| `country_counts[]` | The same as plain counts, for every country |
| `paired_forms[]` | Forms compared on the same addresses |
| `latency[]` | Response times per geocoder across all batches, when there are two or more |
| `runs[]` | When each run started and finished, and its concurrency |
| `agreement[]` | How often each pair of geocoders agrees |
| `agreement_counts[]` | The same as plain counts, per country |
| `speed[]`, `speed_summary[]` | Speed test results, per rate and overall |
| `misses[]` | Example misses |
| `miss_files[]` | Where to find the full lists of misses |

## `batches[]`

| Field | Contents |
| --- | --- |
| `id`, `corpus`, `title` | Batch name, data source, and the source's full name |
| `class` | `open`, or `fetch-only` for `uls` and `ppp` |
| `snapshot`, `seed`, `command` | Release of the data, random seed, and the command that made the batch |
| `rows`, `size` | Addresses in the batch, and the number asked for |
| `countries`, `named_only` | Filters used |
| `max_source_share`, `max_country_share` | Largest share allowed from one group or country (`1`: no limit) |
| `max_per_address` | Times one address can appear (`0`: no limit) |
| `sources`, `largest_source`, `largest_share` | Number of groups, the largest, and its share |
| `reference` | `publisher` if the source has coordinates, otherwise `none` |
| `set_aside` | Groups whose coordinates aren't trusted, and why |
| `country_rows` | Addresses per country |
| `examples` | The first few addresses. Not given for `uls` and `ppp`. |

## `accuracy[]`

Each entry has a `batch`, `system` and `form`. Unless noted, shares are of `counted`.

| Field | Contents |
| --- | --- |
| `rows` | Addresses that can be sent in this form |
| `out_of_coverage`, `missing`, `counted` | Addresses in countries not covered, still unanswered, and scored |
| `answered`, `no_match`, `errors` | Share with each result |
| `outcomes` | The same in more detail: `match`, `no_match`, `http_error`, `timeout`, `parse_error` |
| `levels`, `house_level` | Share at each level of precision, and at house level |
| `house_match` | Share at house level, leaving out answers clearly for a different house: another number, another country, or over 1 km from the source's coordinates (unless its street and postcode are the ones sent). The report shows those as doubtful addresses. `null` for `made-up-number`. |
| `house_unchecked` | The part of `house_match` whose number couldn't be compared, because no house number was found in the address or none was returned |
| `house_same_number` | Share at house level with the house number that was sent |
| `with_reference` | Number of scored addresses with trusted coordinates |
| `within_m` | Share of `with_reference` within 10, 100 and 1,000 m |
| `within_m_answered` | The same, for answered addresses only |
| `p50_m`, `p95_m` | Median and 95th percentile distance of the answers |
| `distance_cdf` | `[metres, share]` pairs for drawing a distance curve |
| `house_within_100m`, `house_over_10km` | House-level answers within 100 m or beyond 10 km, as a share of `with_reference` |
| `country_checked`, `wrong_country` | Answers whose country could be checked, and the share that were wrong |
| `consistency_rows`, `consistency_forms` | Addresses and forms compared for consistency |
| `same_all_forms` | Share of `consistency_rows` that landed within 100 m in every form |
| `latency_p50_ms`, `latency_p90_ms`, `latency_p99_ms` | Response times during the run |

These are only filled in for `made-up-number`. Lower is better for both shares.

| Field | Contents |
| --- | --- |
| `made_up_at_house` | Share answered at house level, with any number |
| `made_up_echoed` | Share answered at house level with the made-up number |
| `mutations_from_field`, `mutations_inferred`, `mutations_unverified` | How many original numbers came from the source's own field, were read from the street, or weren't recorded |

## Other sections

These use the one-line form, or the first form sent if there is no one-line form. An empty `country` means the address had none.

| Section | Fields |
| --- | --- |
| `by_country[]` | `batch`, `system`, `country`, `rows`, `answered`, `house_level`, `house_match`, `within_100m`, `p50_m`, `house_within_100m`, `house_over_10km`, `country_checked`, `wrong_country` |
| `country_counts[]` | `batch`, `system`, `country`, `counted`, `answered`, `house_level`, `house_match`, `with_reference`, `answered_with_reference`, `within_100m`, `within_1km`, `within_10km`, `country_checked`, `wrong_country` |
| `latency[]` | `system`, `requests`, `p50_ms`, `p90_ms`, `p99_ms` |

The rest work as follows:

- **`paired_forms[]`**: `rows` is the number of addresses sent in every form, and `within_100m` gives the count within 100 m for each form.
- **`runs[]`**: `started`, `finished` and `concurrency`. Times are UTC, and `finished` is `null` for an incomplete run.
- **`agreement[]`**: each of its `pairs` has geocoders `a` and `b`, `both` (addresses both answered at house level) and `within_100m` (the share of those that agree). `agreement_counts[]` gives the same per country, as counts.
- **`misses[]`**: `batch`, `system`, `id`, `line`, `country`, `outcome`, `level`, `distance_m`, `returned` (the place the geocoder named) and `problem`. `problem` is the first that applies of `no_answer`, `wrong_country`, `over_10km` and `over_100m`.
- **`miss_files[]`**: `batch`, `system`, `rows`, `bytes` and `file`, the path to the full list. `file` is `null` in an export.

### `speed[]` and `speed_summary[]`

`speed[]` has one entry per rate. With several runs, the figures come from the middle run.

| Field | Contents |
| --- | --- |
| `rate`, `achieved` | Requests per second, as planned and as measured |
| `runs`, `p99_spread_ms` | Number of runs, and how far apart their p99 times were |
| `p50_ms`, `p99_ms`, `p999_ms` | Response times |
| `errors` | Share of requests that failed or were dropped |
| `held` | Whether the geocoder passed at this rate |

`speed_summary[]` has one entry per geocoder and batch.

| Field | Contents |
| --- | --- |
| `held_rate` | The highest rate it passed |
| `vcpus`, `per_vcpu` | vCPUs, and `held_rate` divided by them |
| `warmup_s`, `duration_s`, `command` | Test settings, times in seconds |
| `remote` | `true` for a public service, which isn't speed tested |
| `one_at_a_time_p50_ms`, `one_at_a_time_p99_ms` | For public services, response times from the accuracy run |

## Comparison files

`addrbench compare` writes `compare.json`, a readable `compare.txt`, and three lists of addresses.

In `compare.json`, `baseline` and `candidate` name the two runs, and `baseline_form` and `candidate_form` the forms compared. `batches` has an entry for each batch:

| Field | Contents |
| --- | --- |
| `batch`, `batch_sha256` | Batch name, and a checksum of its contents |
| `rows`, `ineligible`, `paired` | All addresses, those that can't be sent in these forms, and those compared |
| `baseline_out_of_coverage`, `candidate_out_of_coverage` | Addresses in countries that side doesn't cover |
| `baseline_missing`, `candidate_missing` | Addresses that side hasn't answered yet |
| `baseline_version`, `candidate_version` | The version each side gave in its disclosure file |
| `baseline_identity`, `candidate_identity` | A checksum of each run's setup |
| `metrics` | Results for each metric |

Each metric counts addresses: `rows` compared, how many were true for the `baseline` and the `candidate`, how many were `gained` and `lost`, and the `net` change.

| Metric | True when |
| --- | --- |
| `answered`, `error` | The geocoder found a match, or returned an error |
| `house` | The answer was at house level, with any number |
| `house_match` | The answer was at house level, and not clearly for a different house. Not given for made-up numbers. |
| `within_100m`, `within_1km` | The answer was that close |
| `house_within_100m`, `house_over_10km` | A house-level answer was that close, or that far away |
| `wrong_country` | The answer was in the wrong country |
| `echoed_number` | The made-up house number was repeated back |

A metric is left out if no address could be checked for it.

### The address lists

- `regressed.jsonl`: addresses that got worse on any metric, even if they improved on another
- `improved.jsonl`: addresses that only got better
- `changes.jsonl`: every address whose answer changed at all

For real addresses, `house` and `house_within_100m` accept any house number, so a change in only those counts as neither better nor worse.

Each line has the `batch`, `id`, `country` and `source`, both answers (`baseline` and `candidate`), and the metrics `gained` and `lost`. `input` is the address that was sent, and `candidate_input` is the second version when comparing forms. Neither is given for `uls` and `ppp`.
