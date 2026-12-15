//! End-to-end tests for the ``pfd`` CLI binary.

use std::path::Path;
use std::process::Command;

use pfd::elements::STANDARD;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_pfd")
}

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn help_and_version_succeed() {
    let help = Command::new(bin()).arg("--help").output().unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8(help.stdout).unwrap();
    assert!(stdout.contains("--version"));
    assert!(stdout.contains("--slide"));

    let ver = Command::new(bin()).arg("--version").output().unwrap();
    assert!(ver.status.success());
    let ver_out = String::from_utf8(ver.stdout).unwrap();
    assert_eq!(ver_out.trim(), format!("pfd {}", env!("CARGO_PKG_VERSION")));

    let short_ver = Command::new(bin()).arg("-V").output().unwrap();
    assert!(short_ver.status.success());
    assert_eq!(String::from_utf8(short_ver.stdout).unwrap(), ver_out);
}

#[test]
fn list_elements_and_describe_have_complete_summaries() {
    let out = Command::new(bin()).arg("--list-elements").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), STANDARD.len());
    for line in &lines {
        assert!(
            line.trim_end().ends_with('.'),
            "element summary looks truncated: {line}"
        );
    }

    let desc = Command::new(bin()).args(["--describe", "valve"]).output().unwrap();
    assert!(desc.status.success());
    let desc_out = String::from_utf8(desc.stdout).unwrap();
    assert!(desc_out.contains("default ports:"));
    assert!(desc_out.contains("'in'") && desc_out.contains("'out'"));
}

#[test]
fn invalid_cli_arguments_report_full_usage_and_exit_2() {
    let bad = Command::new(bin()).arg("--unknown-flag").output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let stderr = String::from_utf8(bad.stderr).unwrap();
    assert!(stderr.contains("[--slide {full,half}]"), "truncated usage: {stderr}");
    assert!(stderr.contains("[spec]"), "truncated usage: {stderr}");
    assert!(stderr.contains("unrecognized arguments: --unknown-flag"));

    for bad_font in ["NaN", "inf", "0", "-5"] {
        let res = Command::new(bin())
            .args([
                repo().join("examples/feed_heating.json").to_str().unwrap(),
                "--fontsize",
                bad_font,
            ])
            .output()
            .unwrap();
        assert_eq!(res.status.code(), Some(2), "fontsize={bad_font}");
    }

    let bad_bool = Command::new(bin()).arg("--no-labels=yes").output().unwrap();
    assert_eq!(bad_bool.status.code(), Some(2));
    assert!(
        String::from_utf8(bad_bool.stderr)
            .unwrap()
            .contains("does not take a value")
    );
}

#[test]
fn cli_renders_svg_png_pdf_xlsx_slide_and_freeze() {
    let tmp = std::env::temp_dir().join(format!("pfd_cli_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let spec = repo().join("examples/feed_heating.json");

    for (name, check_prefix) in [
        ("out.svg", b"<?xml" as &[u8]),
        ("out.png", b"\x89PNG\r\n\x1a\n"),
        ("out.pdf", b"%PDF-"),
        ("out.xlsx", b"PK\x03\x04"),
    ] {
        let out_path = tmp.join(name);
        let res = Command::new(bin())
            .args([spec.to_str().unwrap(), "-o", out_path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(res.status.success(), "{name}: {}", String::from_utf8_lossy(&res.stderr));
        let bytes = std::fs::read(&out_path).unwrap();
        assert!(bytes.starts_with(check_prefix), "{name} header mismatch");
    }

    // Slide mode + snapshot
    let slide_svg = tmp.join("slide.svg");
    let snap = tmp.join("snap.json");
    let res = Command::new(bin())
        .args([
            spec.to_str().unwrap(),
            "--slide",
            "half",
            "-o",
            slide_svg.to_str().unwrap(),
            "--snapshot",
            snap.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(res.status.success(), "{}", String::from_utf8_lossy(&res.stderr));
    let svg_text = std::fs::read_to_string(&slide_svg).unwrap();
    assert!(svg_text.contains(r#"width="6in" height="5.3in""#));
    assert!(snap.exists());

    // Freeze
    let frozen = tmp.join("frozen.json");
    let res = Command::new(bin())
        .args([spec.to_str().unwrap(), "--freeze", frozen.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(res.status.success(), "{}", String::from_utf8_lossy(&res.stderr));
    let frozen_text = std::fs::read_to_string(&frozen).unwrap();
    assert!(frozen_text.contains("\"frozen\""));

    // Extension check must ignore dots in parent directory name
    let dot_dir = tmp.join("dir.svg");
    std::fs::create_dir_all(&dot_dir).unwrap();
    let bad_out = dot_dir.join("noext");
    let res = Command::new(bin())
        .args([spec.to_str().unwrap(), "-o", bad_out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!res.status.success());

    let _ = std::fs::remove_dir_all(&tmp);
}
