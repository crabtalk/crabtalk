use berm_api::schema::{self, Validator};
use serde_json::json;

#[test]
fn reusable_validators_preserve_results_and_errors() {
    let schema = json!({"type":"object","properties":{"count":{"type":"integer","minimum":1}},"required":["count"],"additionalProperties":false});
    let validator = Validator::try_from(&schema).unwrap();
    for value in [
        json!({"count":1}),
        json!({"count":100}),
        json!({"count":0}),
        json!({"count":"one"}),
        json!({}),
        json!({"count":1,"other":true}),
    ] {
        assert_eq!(
            validator.validate(&value).map_err(|e| e.to_string()),
            schema::validate(&schema, &value).map_err(|e| e.to_string())
        );
    }
    assert!(Validator::try_from(&json!({"type":"invalid"})).is_err());
}

#[test]
fn redacting_replaces_write_only_values_wherever_the_schema_puts_them() {
    let secret = json!({"type":"string","writeOnly":true});
    let schema = json!({"type":"object","properties":{
        "name":{"type":"string"},
        "key":{"anyOf":[secret,{"type":"null"}]},
        "unset":{"anyOf":[secret,{"type":"null"}]},
        "keys":{"type":"array","items":secret},
        "shops":{"type":"object","additionalProperties":{
            "type":"object","properties":{"token":secret,"host":{"type":"string"}}
        }}
    }});
    assert!(schema::secret(&schema));
    assert!(!schema::secret(&schema["properties"]["name"]));
    let mut input = json!({
        "name":"acme","key":"k1","unset":null,"keys":["k2","k3"],
        "shops":{"one":{"token":"k4","host":"a.example.com"}}
    });
    schema::redact(&schema, &mut input);
    assert_eq!(
        input,
        json!({
            "name":"acme","key":schema::REDACTED,"unset":null,
            "keys":[schema::REDACTED,schema::REDACTED],
            "shops":{"one":{"token":schema::REDACTED,"host":"a.example.com"}}
        })
    );
}
