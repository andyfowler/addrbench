# Data sources

addrbench draws its test addresses from seven public datasets. `addrbench sample <source>` downloads one and picks a batch of addresses from it; `addrbench sample all` does this for all seven.

In `report.json` and the repository's folder names, a data source is somtimes called a *corpus*.

| Source | Coverage | Coordinates | Publisher's terms | Addresses in reports |
| --- | --- | --- | --- | --- |
| [`atp`](#all-the-places-atp) | Worldwide | From the brand | CC0 1.0 | Yes |
| [`fsq`](#foursquare-open-source-places-fsq) | Worldwide | From Foursquare | Apache 2.0 | Yes |
| [`lei`](#legal-entity-headquarters-lei) | Worldwide | None | CC0 1.0 | Yes |
| [`openalex`](#scholarly-affiliations-openalex) | Worldwide | None | CC0 1.0 | Yes |
| [`uspto`](#us-trademark-owners-uspto) | Worldwide | None | US government work | Yes |
| [`uls`](#us-amateur-radio-licensees-uls) | US | None | US government work | No |
| [`ppp`](#us-ppp-borrowers-ppp) | US | None | US government work | No |

With coordinates, addrbench can measure how far off each answer is. Without them, it compares how often geocoders answer, how precise they claim to be, and [how often they agree](methodology.md#agreement).

## How addresses are chosen

By default, every batch follows the same rules:

- **50,000 addresses**, or fewer if the source runs out (`--size`).
- **Each address appears once** (`--max-per-address`, where `0` means no limit).
- **No country supplies more than 5%** of a worldwide batch (`--max-country-share`, where `1` means no limit). Without this, a few countries would dominate. The limit is off when you choose countries with `--country`, and for the US-only sources.
- **No group supplies more than 1%** (`--max-source-share`). A group is one All The Places scraper, one Foursquare city or one OpenAlex institution. The other sources have no groups.

The choice is random but repeatable: the same seed and the same release of the data always give the same addresses. The default seed is 1. Change it with `--seed` to draw a different set:

```sh
addrbench sample fsq --seed 2 --name fsq-seed-2
```

The batch name doesn't include the seed, so use `--name` to keep both sets, or `--force` to replace the old one. `sample all` accepts `--seed` and `--force`, but not `--name`.

`fsq`, `lei`, `openalex`, `uspto` and `ppp` use a fixed release by default. `atp` and `uls` use the latest weekly release, so they change over time. To repeat an `atp` draw, name the release with `--snapshot`. The FCC only keeps the current week of `uls`, so save your download if you need to repeat it.

Each batch is saved with a `manifest.toml`, which records the exact command that made it, and a `funnel.toml`, which counts the addresses left out and why.

## What gets left out

The data is messy, so addrbench drops records that wouldn't make a fair test, such as PO boxes, missing streets, and addresses with neither a city nor a postcode. The rules vary a little by source.

This is what remained at the last count:

| Source | Release | Records | Usable | Distinct addresses |
| --- | --- | --: | --: | --: |
| `fsq` | 2025-02-06 | 103,555,433 | 47,268,907 | Not counted |
| `lei` | 2026-12-12 | 3,526,471 | 1,756,362 | 1,368,775 |
| `openalex` | 2025-07-27 | 106,082,540 | 8,615,442 | 820,984 |
| `uspto` | 2026-11-30 | 35,937,689 | 27,036,950 | 5,206,914 |

The August 2026 release of `atp` had 3,355,430 usable records.

## The sources

### All The Places (`atp`)

[All The Places](https://www.alltheplaces.xyz/) scrapes shop and office locations from brands' own websites and publishes a new release each week. The coordinates are the brand's own.

- Keeps places with a name or brand, an address and coordinates. `--all-rows` also keeps unnamed places.
- `--source` and `--exclude-source` include or exclude scrapers by name.
- Two scrapers, `sok_tr` and `square_habitat_fr`, publish latitude and longitude swapped. Their addresses are still sent, but not scored on distance.

### Foursquare Open Source Places (`fsq`)

[Foursquare's open dataset](https://opensource.foursquare.com/os-places/) covers more than 100 million venues, with Foursquare's coordinates. Outside the US, many addresses read as people typed them, with landmarks and local scripts.

- Keeps open places whose street address contains a number.
- Drops places that share their exact coordinates with 49 or more others. Those points are usually the middle of a city or country.
- Newer releases need a Foursquare account, so addrbench uses the 2025-02-06 release. It downloads [a smaller copy](https://huggingface.co/datasets/contrail-labs/os-places-slim) (4.6 GB) with the same records and fewer columns. It also accepts [the full copy](https://source.coop/fused/fsq-os-places) (16.9 GB) through `--from`.
- Foursquare's license and notice files, and a note of what addrbench changed, are saved with each batch and export.

### Legal entity headquarters (`lei`)

[GLEIF](https://www.gleif.org/en/lei-data/gleif-golden-copy) publishes the global register of legal entity identifiers. addrbench uses the headquarters address, because the legal address often belongs to a registered agent.

- Keeps active entities with a current registration.
- Drops funds, which are listed at their administrator's address, and sole proprietors, who may be listed at home.
- Removes care-of lines and PO boxes, and keeps the rest of the address.
- Strong in Europe and India; thin in Japan, Korea and Russia.

### Scholarly affiliations (`openalex`)

Authors of scholarly papers often write a street address in their affiliation, such as "Department of Chemistry, University of Connecticut, 55 North Eagleville Road, Storrs, CT 06269, USA". addrbench picks these addresses out of the affiliation text in [OpenAlex](https://openalex.org/), using [a list of unique affiliations](https://huggingface.co/datasets/cometadata/20250727-unique-openalex-affiliations-w-ror-ids).

- Keeps text that ends in a country and contains a recognizable street.
- Drops addresses in former countries and old four-digit German postcodes.
- The text is undated, so some addresses may be decades old. Most belong to universities, hospitals and research institutes.

### US trademark owners (`uspto`)

Owners give their own address when they file a US trademark. The records come from the US Patent and Trademark Office, through [a converted copy on Hugging Face](https://huggingface.co/datasets/illeatmyhat/uspto-trademarks).

- Keeps filings from 2000 onward whose street address contains a number.
- Removes care-of lines and PO boxes, and repairs garbled characters (`MalmÃ¶` becomes `Malmö`).
- Includes companies and individuals, so some are home addresses. They are already public record.
- The country on file is sometimes the owner's nationality, so addrbench doesn't score "wrong country" for this source.

### US amateur radio licensees (`uls`)

Mailing addresses of active amateur radio licensees, from the [FCC's licensing database](https://opendata.fcc.gov/Wireless/FCC-Universal-Licensing-System-ULS-/x28i-i4z4).

### US PPP borrowers (`ppp`)

Addresses of businesses that took Paycheck Protection Program loans, from the [Small Business Administration](https://data.sba.gov/dataset/ppp-foia). The SBA [asks for credit](https://www.sba.gov/about-sba/open-government/about-the-sba-gov-website/) when its data is reused.

## Home addresses in `uls` and `ppp`

Both are public records, but many licensees and sole proprietors use their home address. addrbench therefore leaves these addresses out of reports and exports. You can still see the results locally on your machine. Reports and manifests label these two sources `fetch-only`, and the others `open`.

Two things to keep in mind:

- Addresses are sent to whichever geocoder you test, so use a server you trust.
- Exports still include record IDs and hashes, which can be matched to the original download. See [Share results](usage.md#share-results).

## Licenses

The [MIT license](../LICENSE) covers addrbench itself. Each dataset keeps its publisher's terms, listed in the table at the top. US government works generally have no US copyright, though [other restrictions can apply](https://www.usa.gov/government-copyright).
