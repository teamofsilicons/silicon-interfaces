//! Structural validation before settings enter a durable registry operation.
//! Accounts remains the authority for semantic flow and branding validation.
use serde_json::{Map, Value};

fn object<'a>(
    value: &'a Value,
    keys: &[&str],
    path: &str,
) -> Result<&'a Map<String, Value>, String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{path} must be an object."))?;
    if map.keys().any(|key| !keys.contains(&key.as_str())) {
        return Err(format!(
            "{path} contains an unsupported field. Provider credentials cannot be stored in interface settings."
        ));
    }
    Ok(map)
}
fn text(value: &Value, max: usize, nullable: bool) -> bool {
    (nullable && value.is_null()) || value.as_str().is_some_and(|s| s.chars().count() <= max)
}
fn strings(value: &Value, count: usize, max: usize, allowed: Option<&[&str]>) -> bool {
    value.as_array().is_some_and(|items| {
        items.len() <= count
            && items.iter().all(|item| {
                item.as_str().is_some_and(|s| {
                    s.chars().count() <= max && allowed.is_none_or(|choices| choices.contains(&s))
                })
            })
    })
}
const DETAILS: &[&str] = &["email", "phone", "dob", "timezone"];
const METHODS: &[&str] = &["email", "phone", "google", "apple"];

pub(super) fn validate(value: &Value) -> Result<(), String> {
    if value.to_string().len() > 65_536 {
        return Err("Sign-in settings cannot exceed 64 KiB.".into());
    }
    let config = object(
        value,
        &[
            "public_client",
            "methods",
            "method_order",
            "copy",
            "required_fields",
            "optional_fields",
            "flow",
            "allow_signup",
            "remember_browser",
            "allowed_email_domains",
            "min_age",
        ],
        "signin_config",
    )?;
    for (key, value) in config {
        let valid = match key.as_str() {
            "public_client" | "allow_signup" | "remember_browser" => value.is_boolean(),
            "methods" => object(value, METHODS, "signin_config.methods")?
                .values()
                .all(Value::is_boolean),
            "method_order" => strings(value, 4, 10, Some(METHODS)),
            "required_fields" | "optional_fields" => strings(value, 4, 10, Some(DETAILS)),
            "allowed_email_domains" => strings(value, 100, 253, None),
            // Accounts also checks that the birth date is asked for.
            "min_age" => {
                value.is_null() || value.as_u64().is_some_and(|age| (1..=21).contains(&age))
            }
            "copy" => {
                let copy = object(
                    value,
                    &[
                        "title",
                        "subtitle",
                        "terms_url",
                        "privacy_url",
                        "support_email",
                        "opening_title",
                        "signup_title",
                        "signup_subtitle",
                    ],
                    "signin_config.copy",
                )?;
                copy.iter().all(|(key, value)| {
                    text(
                        value,
                        match key.as_str() {
                            "title" | "opening_title" | "signup_title" => 80,
                            "subtitle" | "signup_subtitle" => 200,
                            "support_email" => 320,
                            _ => 4096,
                        },
                        true,
                    )
                })
            }
            "flow" if value.is_null() => true,
            "flow" => {
                let flow = object(value, &["steps", "review"], "signin_config.flow")?;
                if flow.get("review").is_some_and(|value| !value.is_boolean()) {
                    return Err("signin_config.flow.review must be a boolean.".into());
                }
                if let Some(steps) = flow.get("steps") {
                    let steps = steps
                        .as_array()
                        .filter(|steps| !steps.is_empty() && steps.len() <= 8)
                        .ok_or("Use 1–8 sign-in flow steps.")?;
                    for step in steps {
                        let step = object(
                            step,
                            &[
                                "id",
                                "fields",
                                "title",
                                "subtitle",
                                "continue_label",
                                "layout",
                            ],
                            "signin_config.flow.steps",
                        )?;
                        for (key, value) in step {
                            let valid = match key.as_str() {
                                "id" => text(value, 40, false),
                                "fields" => strings(value, 4, 10, Some(DETAILS)),
                                "title" => text(value, 80, true),
                                "subtitle" => text(value, 200, true),
                                "continue_label" => text(value, 30, true),
                                "layout" => {
                                    value.is_null()
                                        || value.as_str().is_some_and(|s| {
                                            ["card", "split", "minimal"].contains(&s)
                                        })
                                }
                                _ => false,
                            };
                            if !valid {
                                return Err(
                                    "A sign-in flow step has an invalid field value.".into()
                                );
                            }
                        }
                    }
                }
                true
            }
            _ => false,
        };
        if !valid {
            return Err(format!("signin_config.{key} has an invalid value."));
        }
    }
    Ok(())
}

/// Branding is a public configuration object too; never persist a provider-secret
/// structure smuggled into an otherwise rejected upstream branding patch.
pub(super) fn reject_credentials(value: &Value) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let normalized = key
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .flat_map(char::to_lowercase)
                    .collect::<String>();
                if [
                    "secret",
                    "clientsecret",
                    "googleclientsecret",
                    "privatekey",
                    "appleprivatekey",
                    "accesstoken",
                    "refreshtoken",
                    "password",
                    "authorization",
                    "cookie",
                    "stk",
                ]
                .contains(&normalized.as_str())
                {
                    return Err("Credentials cannot be stored in interface configuration.".into());
                }
                reject_credentials(value)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                reject_credentials(item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn credentials_and_malformed_settings_are_rejected_before_persistence() {
        for value in [
            json!({"google":{"client_secret":"test-only"}}),
            json!({"apple":{"private_key":"test-only"}}),
            json!({"flow":{"steps":[{"id":"contact","fields":["email"],"client_secret":"test-only"}]}}),
            json!({"copy":{"title":{"private_key":"test-only"}}}),
            json!({"methods":{"email":true,"password":"test-only"}}),
            json!([]),
            json!({"public_client":"true"}),
            json!({"copy":{"title":"x".repeat(70_000)}}),
        ] {
            assert!(validate(&value).is_err());
        }
        assert!(
            reject_credentials(&json!({"light":{"nested":[{"clientSecret":"test-only"}]}}))
                .is_err()
        );
    }
    #[test]
    fn safe_custom_flow_and_copy_are_supported() {
        assert!(validate(&json!({"public_client":true,"methods":{"email":true},"method_order":["email"],"required_fields":["email"],"optional_fields":["timezone"],"allow_signup":false,"remember_browser":true,"allowed_email_domains":["example.test"],"copy":{"title":"Sign in","terms_url":null},"flow":{"steps":[{"id":"contact","fields":["email"],"title":"Your email","subtitle":null,"continue_label":"Next","layout":"card"},{"id":"location","fields":["timezone"]}],"review":true}})).is_ok());
    }
    #[test]
    fn a_minimum_age_is_a_whole_number_of_years_or_nothing() {
        for value in [json!(1), json!(18), json!(21), json!(null)] {
            assert!(validate(&json!({"required_fields":["dob"],"min_age":value})).is_ok());
        }
        for value in [
            json!(0),
            json!(22),
            json!(-18),
            json!(17.5),
            json!("18"),
            json!(true),
        ] {
            assert!(validate(&json!({"required_fields":["dob"],"min_age":value})).is_err());
        }
    }
}
