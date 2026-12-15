//! Every case under ``tests/cases/invalid`` is refused with its expected error
//! and message.

use std::path::Path;

use pfd::Flowsheet;

const INVALID: &[(&str, &str, &str)] = &[
    ("bad_anchor", "ValueError", "anchor must be one of"),
    ("bad_label_pos", "ValueError", "label_pos must be one of"),
    ("bad_layout", "ValueError", "layout must be one of"),
    ("bad_mount", "ValueError", "instrument mount must be"),
    ("bad_port_side", "ValueError", "port side must be N/S/E/W"),
    ("bad_rotation", "ValueError", "rotation must be one of"),
    ("bad_rows", "ValueError", "rows must be one of"),
    ("bad_slide", "ValueError", "slide must be one of"),
    ("bad_tee_arms", "ValueError", "tee arms must be a combination"),
    ("bad_utility_lead", "ValueError", "utility lead must be at least 1"),
    ("bad_utility_point", "ValueError", "utility point must be one of"),
    ("bad_valve_kind", "ValueError", "valve kind must be one of"),
    ("bad_version", "ValueError", "unsupported flowsheet format version"),
    ("drum_too_short", "ValueError", "vertical_drum height must be >="),
    ("duplicate_id", "ValueError", "duplicate id 'P-1'"),
    ("end_without_port", "ValueError", "must look like 'ID.port'"),
    ("header_branch_not_centred", "ValueError", "needs aligned S and N"),
    (
        "header_branch_out_of_range",
        "ValueError",
        "branch index 5 out of range",
    ),
    ("header_no_branches", "ValueError", "header needs at least one branch"),
    ("id_reserved", "ValueError", "ids starting with '_' are reserved"),
    ("id_with_dot", "ValueError", "must be non-empty and contain no '.'"),
    ("negative_elevation", "ValueError", "elevation must be >= 0"),
    ("negative_level", "ValueError", "level must be >= 0"),
    ("odd_width", "ValueError", "width must be an even number"),
    ("too_many_beds", "ValueError", "too short for 9 beds"),
    ("unknown_connection_key", "ValueError", "unknown keys ['via']"),
    ("unknown_custom_key", "ValueError", "unknown keys ['colour']"),
    ("unknown_custom_shape", "ValueError", "unknown shape type 'star'"),
    ("unknown_element_key", "ValueError", "element parameters go in 'params'"),
    ("unknown_equipment", "KeyError", "unknown equipment 'P-9'"),
    ("unknown_inline_key", "ValueError", "unknown inline item keys ['tag']"),
    ("unknown_inline_type", "KeyError", "unknown element type 'sight_glass'"),
    ("unknown_line_kind", "ValueError", "kind must be one of"),
    ("unknown_line_style_key", "ValueError", "unknown line style keys"),
    ("unknown_port", "KeyError", "unknown port 'suction'"),
    ("unknown_top_key", "ValueError", "unknown top-level keys ['order']"),
    ("unknown_type", "KeyError", "unknown element type 'crystallizer'"),
    ("zero_span", "ValueError", "span must be >= 1"),
    (
        "frozen_missing_keys",
        "ValueError",
        "frozen: must have exactly the keys",
    ),
    ("revision_bad_remove", "ValueError", "must be an id or"),
    ("revision_change_lost_port", "KeyError", "has no port 'bottom'"),
    ("revision_change_unknown", "KeyError", "change: no item 'X'"),
    ("revision_change_unknown_key", "ValueError", "unknown keys ['kind']"),
    ("revision_duplicate_element", "ValueError", "duplicate id 'A'"),
    ("revision_duplicate_id", "ValueError", "revision id 'R1' is taken"),
    ("revision_remove_no_line", "KeyError", "no line A.in -> F.tail"),
    ("revision_remove_unknown", "KeyError", "no item 'X' on the sheet"),
    ("revision_unknown_equipment", "KeyError", "unknown equipment 'Z'"),
    ("revision_unknown_key", "ValueError", "unknown keys ['colour']"),
];

#[test]
fn invalid_cases_are_refused_with_their_message() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = repo.join("tests/cases/invalid");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    let mut listed: Vec<String> = INVALID.iter().map(|(n, _, _)| (*n).to_string()).collect();
    listed.sort();
    assert_eq!(
        listed, on_disk,
        "INVALID list must cover every file in tests/cases/invalid"
    );

    let mut failed = Vec::new();
    for &(name, kind, msg) in INVALID {
        let text = std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap();
        let result = Flowsheet::from_json(&text).and_then(|fs| fs.build(4, true));
        match result {
            Err(e) if e.kind() == kind && e.message().contains(msg) => eprintln!("ok   {name}"),
            Err(e) => {
                eprintln!("FAIL {name}: {e} (want {kind}: {msg})");
                failed.push(name.to_string());
            }
            Ok(_) => {
                eprintln!("FAIL {name}: built (want {kind}: {msg})");
                failed.push(name.to_string());
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
