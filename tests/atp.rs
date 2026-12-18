//! All The Places on the committed fixture (a CC0 cut of real runs): the parser and the sampler.

use std::collections::HashMap;
use std::path::PathBuf;

use addrbench::corpus::atp::Atp;
use addrbench::corpus::{Snapshot, Source};
use addrbench::row::Row;
use addrbench::sample::{Filter, draw};

fn fixture() -> Snapshot {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sources/atp/fixture.zip");
    Snapshot { corpus: "atp".into(), id: "fixture".into(), path, ..Default::default() }
}

#[test]
fn parses_the_fixture() {
    let rows = std::sync::Mutex::new(Vec::new());
    let stats = Atp.read(&fixture(), &|r| rows.lock().unwrap().push(r)).unwrap();
    let rows = rows.into_inner().unwrap();
    assert_eq!((stats.files, stats.read, stats.rows), (9, 832, 817));
    assert_eq!(rows.len(), 817);
    let row = rows.iter().find(|r| r.source_id == "aZgq-SJ89SkP0Lt1BXiKl2SZtRk=").unwrap();
    let want = Row {
        id: Row::make_id("atp", "aZgq-SJ89SkP0Lt1BXiKl2SZtRk="),
        corpus: "atp".into(),
        source: "tomtom".into(),
        source_id: "aZgq-SJ89SkP0Lt1BXiKl2SZtRk=".into(),
        name: Some("TomTom".into()),
        street: "100 Century Center Court".into(),
        number: Some("100".into()),
        unit: Some("Suite 330".into()),
        city: Some("San Jose".into()),
        region: Some("CA".into()),
        postcode: Some("95112-4512".into()),
        country: Some("US".into()),
        full: None,
        lat: Some(37.3674191),
        lon: Some(-121.916144),
    };
    assert_eq!(row, &want);
    // Name falls back to the brand; no Point, no reference.
    let pub_row = rows.iter().find(|r| r.source == "mcmenamins_us").unwrap();
    assert_eq!((pub_row.name.as_deref(), pub_row.reference()), (Some("McMenamins"), None));
}

#[test]
fn sampling_is_seeded_and_limited() {
    let filter = Filter { named_only: true, need_reference: true, ..Default::default() };
    let ids = |seed| -> Vec<String> {
        let d = draw(&Atp, &fixture(), &filter, 30, seed, 0.2).unwrap();
        assert_eq!(d.rows.len(), 30);
        let mut per_source: HashMap<String, usize> = HashMap::new();
        for r in &d.rows {
            assert!(r.name.is_some() && r.reference().is_some());
            *per_source.entry(r.source.clone()).or_default() += 1;
        }
        assert!(per_source.values().all(|&n| n <= 6), "{per_source:?}");
        d.rows.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(ids(1), ids(1));
    assert_ne!(ids(1), ids(2));
}
