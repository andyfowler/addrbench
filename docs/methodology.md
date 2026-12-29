# How addrbench measures

addrbench sends the same addresses to each geocoder, saves every answer, and scores the saved answers. This page explains what the scores mean. For how the addresses are picked, see [Data sources](sources.md#how-addresses-are-chosen).

## What gets sent

Each address can be sent in up to four forms:

| Form | What the geocoder receives |
| --- | --- |
| `line` | The whole address as one line of text |
| `line-nopostcode` | The same line without its postcode |
| `fielded` | Street, city, postcode and so on, as separate fields |
| `made-up-number` | The one-line address with a house number that probably doesn't exist |

By default addrbench sends `line` for every address, plus `made-up-number` for about a tenth of them. Choose others with `--forms`. Headline scores use `line`.

A one-line query is only the text, so the geocoder has to work out the country itself. `--country-hint` also passes the country, for geocoders that accept it. Those results are saved separately, with `+country` added to the run's label.

Addresses in countries a geocoder doesn't cover are not sent and don't count against it.

## Accuracy

The report keeps four questions separate, rather than blending them into one score.

**Did it answer?** Every request ends as a match, no match, HTTP error, timeout or unreadable response. "Answered" means a match.

**How precise does it _claim_ to be?** Each geocoder's result types are mapped to a common scale: address, parcel, interpolated, street, locality, postcode, region, country or unknown. The first three are called *house level*. This is the geocoder's claim, so it is shown next to distance and never counted as accuracy. A result without a house number can't count as an address.

**Was it the right house?** If a geocoder is asked for 12 Main St and answers with 14 Main St, it found a house, but not the one it was asked for. A *house match* is a house-level answer, leaving out those that are clearly for another house. The report counts those with the broader matches. An answer is for another house when:

- Its number isn't the one in the address.
- Its number is in the address, but only as a floor, unit, kilometer or postcode. For "3rd Floor, 37 Example Esplanade", 3 Example Esplanade is the wrong house.
- It's in a different country from the source. Territories count as part of their country.
- It's more than 1 km from the source's own coordinates, unless it's on the right street and in the right postcode. Only `atp` and `fsq` have coordinates, so addresses from other sources skip this check.

The rule is the same for every geocoder, and uses only the source's own data and the answer.

Unclear cases stay in. 53 for 53A counts, and so does 12-16 for 14, or 46B for "Unit 46B Sample Road", which has no other number that could be the house. A kilometer or unit counts if the answer writes it that way too. Since sources sometimes get the country wrong, a house in another country counts if the address names that country, or has the same postcode and town as the answer. So does an answer that can't be checked, because addrbench found no number in the address or the geocoder didn't return one. The text report shows how many numbers weren't checked. A source's coordinates are sometimes wrong too. That's why a distant house still counts when its postcode is the one sent and its street name is in the address, but the 1 km check still drops some houses that were right. None of these checks change the distance figures.

**How close was it?** This is the distance from the answer to the source's own coordinates, so it is only available for `atp` and `fsq`. Those coordinates can be wrong too.

| Figure | Meaning |
| --- | --- |
| Within 10 m, 100 m, 1 km | Share of all addresses with an answer that close. No answer counts as a miss. |
| Answered, within 100 m | The same, counting only addresses that got an answer. |
| p50, p95 | Half, or 95%, of answers were at least this close. |
| House within 100 m | House-level answers within 100 m, whatever their number, as a share of all addresses. |
| House over 10 km | House-level answers more than 10 km away, as a share of all addresses. |
| Wrong country | Share of answers in a different country from the source, where both are known. Not scored for `uspto`, whose country field is unreliable. |
| Consistency | Share of answered addresses that landed within 100 m in every form sent. |

Rates for groups of fewer than 20 addresses are left blank.

A *miss* is an address with no answer, or one more than 100 m away. The report lists examples, so you can see what went wrong.

### Made-up house numbers

Some geocoders return a confident answer for a house that doesn't exist. To test for this, addrbench adds 100,000 to the house number and sends the address again. The same addresses are used for every geocoder, and only from sources whose addresses can appear in reports.

The report gives the share answered at house level with any number, and the share that repeated the made-up number back. Lower is better for both. A real house nearby still counts against the geocoder here, because it was presented as the house that was asked for.

This is just a stress test: addrbench can't be certain that a number doesn't exist.

House numbers come from the source's field when it has one. Otherwise addrbench reads them from the street, allowing for countries that put the number last. The rules are in `src/row/number.rs`.

## Agreement

Five of the seven sources have no coordinates, so there is nothing to measure distance from. For these, the report shows how often each pair of geocoders lands within 100 m of each other, among addresses both answered at house level.

Agreement doesn't show who is right. Geocoders built on the same data also agree more easily: Nominatim, Photon and Tachyon all use OpenStreetMap.

## Speed

`addrbench speed` sends addresses at a fixed rate and raises the rate in steps: 100, 500, 1,000, 5,000, then 20,000 requests a second. Each step lasts 60 seconds, after a 30-second warm-up.

A geocoder passes a step when 99% of requests finish within 100 ms and at most 0.1% fail or are dropped. The test stops at the first step that fails, and the score is the last one that passed.

Requests go out on schedule even if earlier ones are still waiting, and each is timed from its scheduled start. A slow server can't look faster by holding up the queue.

Public services are never speed tested. For those, the report shows response times from the accuracy run.

## Comparing two runs

`addrbench compare A B` matches the two runs address by address, and counts how many each metric gained and lost. An error or a "no match" is a result and stays in the comparison. An address that one side never received is left out.

A gain means the metric became true, which isn't always good: a gain in `wrong_country` is a new mistake. See [comparison files](report-schema.md#comparison-files) for the details.

## Keeping it fair

- Use the same batches and forms for every geocoder.
- Run each geocoder with its documented default settings. If you tune one, report it separately, for example as `nominatim-tuned`.
- For published speed results, use `--runs 3`. The report uses the middle run and shows the spread.
- Only compare speed between runs on the same machine. The report records the CPU, memory and load.
- Publish the saved answers along with the scores, so others can check them.

addrbench can't see what is behind a URL, so record it yourself:

- `--label` gives the run its own label. Use one for each build and its data, such as `nominatim-build-2`.
- `--disclosure FILE` adds details such as version, data dates, index size and tuning. Start from the [template](disclosure.toml). The report lists them under Methodology as reported by you, not measured.
- `machine.toml` in the data directory adds notes about the machine, such as its storage or instance type.

## Resuming and repeating runs

If a run stops, repeat the same command and it continues where it left off. You can also add forms or raise `--rows`. addrbench refuses to continue if the batch, adapter, URL or label has changed, so that one run never mixes two setups.

To test a second build, give the run a [different name](usage.md#compare-two-builds). **`--fresh` starts over and deletes the previous answers.**
