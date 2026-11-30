use super::*;

fn parse(text: &str) -> Json {
    Json::parse(text.as_bytes()).expect("schema")
}

#[test]
fn rewrites_const_variants_as_a_string_enum() {
    // The production failure: a mode property spelled as alternative literals.
    let converted = gemini_schema(&parse(
        r#"{"type":"object","properties":{"mode":{"anyOf":[{"const":"alpha"},{"const":"beta"}]}}}"#,
    ));
    assert_eq!(
        converted.encode(),
        r#"{"properties":{"mode":{"anyOf":[{"enum":["alpha"],"type":"string"},{"enum":["beta"],"type":"string"}]}},"type":"object"}"#
    );
}

#[test]
fn keeps_a_declared_type_next_to_a_const() {
    let converted = gemini_schema(&parse(r#"{"type":["string","null"],"const":"alpha"}"#));
    assert_eq!(
        converted.encode(),
        r#"{"enum":["alpha"],"nullable":true,"type":"string"}"#
    );
}

#[test]
fn keeps_only_the_type_of_a_non_string_literal() {
    let converted = gemini_schema(&parse(r#"{"properties":{"flag":{"const":true}}}"#));
    assert_eq!(
        converted.encode(),
        r#"{"properties":{"flag":{"type":"boolean"}}}"#
    );
}

#[test]
fn inlines_local_definitions_and_drops_the_definition_block() {
    let converted = gemini_schema(&parse(
        r##"{"type":"object","properties":{"inner":{"$ref":"#/$defs/point","description":"own"}},
            "$defs":{"point":{"type":"object","description":"shared","properties":{"x":{"type":"number"}}}}}"##,
    ));
    assert_eq!(
        converted.encode(),
        r#"{"properties":{"inner":{"description":"own","properties":{"x":{"type":"number"}},"type":"object"}},"type":"object"}"#
    );
}

#[test]
fn stops_a_recursive_reference_at_its_second_visit() {
    let converted = gemini_schema(&parse(
        r##"{"$defs":{"node":{"type":"object","properties":{"child":{"$ref":"#/$defs/node"}}}},
            "$ref":"#/$defs/node"}"##,
    ));
    assert_eq!(
        converted.encode(),
        r#"{"properties":{"child":{}},"type":"object"}"#
    );
}

#[test]
fn spells_a_nullable_union_as_the_gemini_flag() {
    let converted = gemini_schema(&parse(r#"{"type":["integer","null"]}"#));
    assert_eq!(converted.encode(), r#"{"nullable":true,"type":"integer"}"#);
}

#[test]
fn folds_one_of_and_all_of_into_what_gemini_understands() {
    let converted = gemini_schema(&parse(
        r#"{"allOf":[{"type":"object","properties":{"a":{"type":"string"}},"required":["a"]},
                    {"properties":{"b":{"type":"string"}},"required":["b"]}],
            "oneOf":[{"type":"string"},{"type":"number"}]}"#,
    ));
    assert_eq!(
        converted.encode(),
        r#"{"anyOf":[{"type":"string"},{"type":"number"}],"properties":{"a":{"type":"string"},"b":{"type":"string"}},"required":["a","b"],"type":"object"}"#
    );
}

#[test]
fn drops_every_keyword_gemini_rejects() {
    let converted = gemini_schema(&parse(
        r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","$id":"urn:x","$comment":"c",
            "type":"object","additionalProperties":false,"patternProperties":{"^a":{"type":"string"}},
            "dependentRequired":{"a":["b"]},"if":{"type":"string"},"then":{"type":"string"},
            "properties":{"count":{"type":"integer","exclusiveMinimum":0,"multipleOf":2,"readOnly":true},
                          "tags":{"type":"array","uniqueItems":true,"items":[{"type":"string"}],"examples":[["a"]]}}}"#,
    ));
    assert_eq!(
        converted.encode(),
        r#"{"properties":{"count":{"type":"integer"},"tags":{"items":{"type":"string"},"type":"array"}},"type":"object"}"#
    );
}

#[test]
fn keeps_a_string_enum_and_drops_a_typed_one_gemini_cannot_hold() {
    let kept = gemini_schema(&parse(r#"{"type":"string","enum":["a","b"]}"#));
    assert_eq!(kept.encode(), r#"{"enum":["a","b"],"type":"string"}"#);
    // Gemini's enum is a repeated string: `1` is rejected as a wrong-typed
    // value, which would cost the request the whole tool call.
    let dropped = gemini_schema(&parse(r#"{"type":"integer","enum":[1,2]}"#));
    assert_eq!(dropped.encode(), r#"{"type":"integer"}"#);
}

#[test]
fn keeps_an_empty_parameter_object_unchanged() {
    let converted = gemini_schema(&parse(r#"{"type":"object","properties":{}}"#));
    assert_eq!(converted.encode(), r#"{"properties":{},"type":"object"}"#);
}

#[test]
fn a_fanned_out_definition_chain_cannot_expand_without_bound() {
    // Every level names the next one twice, so inlining doubles per level: the
    // node budget is what keeps a small declaration from emitting megabytes.
    let mut defs = String::new();
    for level in 0..40 {
        let next = format!(
            r##"{{"type":"object","properties":{{"a":{{"$ref":"#/$defs/l{next}"}},"b":{{"$ref":"#/$defs/l{next}"}}}}}}"##,
            next = level + 1
        );
        defs.push_str(&format!(r#""l{level}":{next},"#));
    }
    defs.push_str(r#""l40":{"type":"string"}"#);
    let converted = gemini_schema(&parse(&format!(
        r##"{{"$ref":"#/$defs/l0","$defs":{{{defs}}}}}"##
    )));
    // Unguarded, this same input expanded to roughly 21MB.
    assert!(
        converted.encode().len() < 400_000,
        "expanded to {} bytes",
        converted.encode().len()
    );
}
