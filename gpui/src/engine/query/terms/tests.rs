use super::{Entry, Filter, Terms};
use crate::engine::{Query, SearchScope};

#[test]
fn quoted_filter_keywords_stay_in_the_filename() {
    let terms = Terms::from(r#"size:>=10 "year ext:txt modified:today end" ext:pdf"#);
    assert_eq!(terms.name(), r#""year ext:txt modified:today end""#);
    assert_eq!(terms.extension(), Some("pdf"));
    assert_eq!(terms.value(Filter::Size), Some(">=10"));
    assert_eq!(terms.value(Filter::Modified), None);
    assert_eq!(
        terms.with_filter(Filter::Extension, None),
        r#"size:>=10 "year ext:txt modified:today end""#
    );
    assert!(!Terms::from(r#""notes ext:txt""#).has_filters());
}

#[test]
fn exact_extension_can_appear_once_between_utf8_search_words() {
    let terms = Terms::from("山  Ext:.TaR.Gz  春");
    assert_eq!(terms.name(), "山 春");
    assert_eq!(terms.extension(), Some("TaR.Gz"));
    assert_eq!(
        terms.with_filter(Filter::Extension, Some("zip")),
        "山 春 ext:zip"
    );
    assert_eq!(terms.with_filter(Filter::Extension, None), "山 春");
    for text in [
        "ext:",
        "ext:.",
        "ext:..png",
        "licensext:pdf",
        "ext:/x",
        "éé🌳",
    ] {
        let terms = Terms::from(text);
        assert_eq!(terms.name(), text);
        assert_eq!(terms.extension(), None);
    }
    assert_eq!(Terms::from("ext:c").name(), "");
    assert_eq!(Terms::from("ext:c ext:h").name(), "ext:h");
}

#[test]
fn editing_one_filter_preserves_the_others_and_the_unfiltered_name() {
    let raw = "山  Ext:.png    東京   sIzE:>=1.5MB modified:yesterday 🐾";
    let terms = Terms::from(raw);
    assert_eq!(terms.name(), "山 東京 🐾");
    assert_eq!(terms.as_str(), raw);
    assert_eq!(terms.value(Filter::Size), Some(">=1.5MB"));
    assert_eq!(terms.extension(), Some("png"));
    let changed = Terms::from(terms.with_filter(Filter::Extension, Some("jpg")));
    assert_eq!(changed.name(), terms.name());
    assert_eq!(changed.extension(), Some("jpg"));
    assert_eq!(changed.value(Filter::Modified), Some("yesterday"));
    assert_eq!(changed.value(Filter::Size), terms.value(Filter::Size));
    let removed = Terms::from(changed.with_filter(Filter::Size, None));
    assert_eq!(removed.value(Filter::Size), None);
    assert_eq!(removed.value(Filter::Modified), Some("yesterday"));
    assert_eq!(removed.name(), terms.name());
    assert_eq!(
        terms.clone().bounds().collect::<Vec<_>>(),
        terms.bounds().collect::<Vec<_>>()
    );
}

#[test]
fn literal_text_and_partial_or_conflicting_expressions_do_not_disappear() {
    for raw in [
        "moon  🌙",
        "size:",
        "size:>",
        "size:3..",
        "size:10MB..1MB",
        "modified:2026-02-31",
        "modified:2026-01-",
        "size:123x",
        "resize:4KB",
        "modified:2026-01-02..2026-01-01",
        "size:>=-42",
        "size:0.1",
    ] {
        let terms = Terms::from(raw);
        assert_eq!(terms.as_str(), raw);
        assert_eq!(terms.name(), raw);
        assert!(!terms.has_filters());
        assert_eq!(terms.bounds().count(), 0);
    }
    assert_eq!(
        Terms::from("size:0 size:9 modified:today modified:yesterday").name(),
        "size:9 modified:yesterday"
    );
    assert_eq!(Terms::from("🐾 size:3.. ext:jpg").name(), "🐾 size:3..");
}

#[test]
fn toolbar_filters_compose_locally_and_keep_scope_during_search() {
    let mut query = Query {
        root: Some(5),
        offset: 200,
        ..Default::default()
    };
    query.set_filter(Filter::Size, Some("1KB..4KB"), true);
    assert_eq!(query.offset, 0);
    assert!(!query.searching());
    assert_eq!(
        query.listing_args().unwrap().1,
        ["5", "--min-size", "1024", "--max-size", "4097"]
    );
    query.set_filter(Filter::Modified, Some("today"), true);
    assert!(!query.searching());
    query.set_category("images", true);
    assert!(query.global_scope() && query.searching());
    query.set_filter(Filter::Extension, Some("png"), true);
    assert!(query.global_scope() && query.searching());
    assert_eq!(query.term.name(), "");
    query.set_scope(SearchScope::Folder);
    query.set_search_term(format!("swan {}", query.term.as_str()));
    query.set_filter(Filter::Size, None, true);
    assert!(query.scoped());
    assert_eq!(query.listing_args().unwrap().1[0], "swan");
    assert_eq!(query.term.extension(), Some("png"));
    query.clear_filters();
    assert_eq!(query.term.as_str(), "swan");
    assert!(query.scoped());
    assert!(query.category.is_empty());
    assert!(!query.term.has_filters());
    query.set_search_term("modified:7d".into());
    query.set_filter(Filter::Modified, None, true);
    assert!(!query.filtered() && !query.searching());
    assert_eq!(query.scope, SearchScope::Automatic);
}

#[test]
fn live_size_requires_a_regular_file_and_date_requires_a_known_timestamp() {
    let row = |id, kind, size, modified| Entry {
        id,
        root_id: 0,
        name: format!("Photo-{id}.PNG"),
        kind: String::from(kind),
        file_type: None,
        extension: Some("PNG".into()),
        category: "images".into(),
        size,
        modified_ms: modified,
        trail: vec![],
    };
    let ms = Terms::from("modified:2024-01-15")
        .bounds()
        .next()
        .unwrap()
        .2;
    let rows = vec![
        row(1, "file", Some(0), Some(ms)),
        row(2, "file", Some(1023), Some(ms - 1)),
        row(3, "file", Some(1024), Some(ms + 1)),
        row(4, "directory", Some(0), Some(ms)),
        row(5, "symlink", Some(0), Some(ms)),
        row(6, "file", None, Some(ms)),
        row(7, "file", Some(0), None),
    ];
    let check = |text: &str| {
        let mut sample = rows.clone();
        sample.retain(Terms::from(text).live_filter(false));
        sample.iter().map(|r| r.id).collect::<Vec<_>>()
    };
    assert_eq!(check("size:<1KB"), [1, 2, 7]);
    assert_eq!(check("size:>=0"), [1, 2, 3, 7]);
    assert_eq!(check("modified:2024-01-15"), [1, 3, 4, 5, 6]);
    assert_eq!(check("photo size:0 ext:png modified:2024-01-15"), [1]);
    assert_eq!(check("PHOTO-3 size:>=1KB ext:png"), [3]);
}
