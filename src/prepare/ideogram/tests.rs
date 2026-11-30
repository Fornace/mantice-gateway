//! Ideogram masks map to fal `mask_url`; unmasked edits are unchanged.
use super::*;

const IMG: &str = "data:image/png;base64,iVBORw0KGgo=";
const MASK: &str = "data:image/png;base64,TUFTSw==";

fn edit(extra: &str, images: usize) -> Result<Json, String> {
    let urls = vec![format!("\"{IMG}\""); images].join(",");
    let text =
        format!(r#"{{"model":"ideogram-v4.5-edit","prompt":"fix","image_urls":[{urls}]{extra}}}"#);
    ideogram_image_edit(&Json::parse(text.as_bytes()).expect("body parses"))
}

#[test]
fn unmasked_edit_sends_no_mask() {
    let out = edit(r#","edit_precision":"high""#, 2).expect("edit");
    let keys: Vec<_> = out.as_object().expect("object").keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "edit_precision",
            "image_url",
            "prompt",
            "reference_image_urls"
        ]
    );
}

#[test]
fn string_and_object_masks_become_mask_url() {
    for extra in [
        format!(r#","mask":"{MASK}""#),
        format!(r#","mask":{{"image_url":"{MASK}"}}"#),
    ] {
        let out = edit(
            &format!(r#"{extra},"edit_precision":"high","size":"auto""#),
            1,
        )
        .expect("masked");
        assert_eq!(out.get("mask_url").and_then(Json::as_str), Some(MASK));
    }
}

#[test]
fn masked_edits_keep_providers_limits() {
    let mask = format!(r#","mask":"{MASK}""#);
    let error = edit(&mask, 5).expect_err("mask takes a reference slot");
    assert!(error.contains("at most three references"), "{error}");
    let error = edit(&format!(r#"{mask},"size":"1024x576""#), 1).expect_err("masked size");
    assert!(error.contains("require size auto"), "{error}");
    let error = edit(r#","mask":{"file_id":"x"}"#, 1).expect_err("file_id");
    assert!(error.contains("Ideogram mask must be"), "{error}");
}

#[test]
fn multipart_mask_file_reaches_mask_url() {
    let boundary = "b";
    let mut raw = Vec::new();
    for (name, file, data) in [
        ("prompt", None, b"fix".as_slice()),
        ("image", Some("a.png"), b"\x89PNG\r\n\x1a\nimage".as_slice()),
        ("mask", Some("m.png"), b"\x89PNG\r\n\x1a\nmask".as_slice()),
        ("edit_precision", None, b"high".as_slice()),
    ] {
        raw.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        raw.extend_from_slice(match file {
            Some(file) => format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: image/png\r\n\r\n"),
            None => format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"),
        }.as_bytes());
        raw.extend_from_slice(data);
        raw.extend_from_slice(b"\r\n");
    }
    raw.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let body =
        prepare_media_multipart(&raw, "multipart/form-data; boundary=b", true).expect("parses");
    let out = ideogram_image_edit(&body).expect("masked edit");
    let mask = out
        .get("mask_url")
        .and_then(Json::as_str)
        .unwrap_or_default();
    assert!(mask.starts_with("data:image/png;base64,"), "{mask}");
    assert_eq!(out.get("reference_image_urls"), None);
}

fn charge(extra: &str) -> Option<f64> {
    ideogram_edit_charge(&Json::parse(format!("{{{extra}}}").as_bytes()).expect("body parses"))
}

#[test]
fn regular_edits_are_priced_per_image_by_quality() {
    assert_eq!(charge(r#""quality":"very_low""#), Some(0.008));
    assert_eq!(charge(r#""quality":"low","n":2"#), Some(0.06));
    assert_eq!(charge(r#""edit_precision":"regular""#), Some(0.06));
    assert_eq!(charge(r#""quality":"high","num_images":3"#), Some(0.66));
}

#[test]
fn precise_edit_has_no_published_price() {
    assert_eq!(charge(r#""edit_precision":"high","quality":"high""#), None);
}

#[test]
fn only_the_fal_ideogram_route_is_priced_per_image() {
    let body = Json::parse(br#"{"quality":"low"}"#).expect("body parses");
    assert_eq!(
        ideogram_route_charge(IDEOGRAM_EDIT_MODEL, "fal", || Some(body.clone())),
        Some(Some(0.03))
    );
    assert_eq!(
        ideogram_route_charge(IDEOGRAM_EDIT_MODEL, "fal", || None),
        Some(None)
    );
    assert_eq!(
        ideogram_route_charge(IDEOGRAM_EDIT_MODEL, "openai", || panic!(
            "body read off route"
        )),
        None
    );
    assert_eq!(
        ideogram_route_charge("other/model", "fal", || panic!("body read off route")),
        None
    );
}
