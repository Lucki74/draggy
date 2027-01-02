//! Minimal scriptlets for `##+js(...)` filters, written here rather than bundled from uBlock Origin.
//! Each is one JavaScript function that the engine calls with the filter's arguments as strings.

use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};
use base64::{Engine as _, engine::general_purpose::STANDARD};

const SHARED: &str = "shared.fn";

/// Name, the other names the lists use for it, body.
const SCRIPTLETS: [(&str, &[&str], &str); 4] = [
    (
        "set-constant.js",
        &["set.js"],
        include_str!("scriptlets/set-constant.js"),
    ),
    (
        "abort-on-property-read.js",
        &["aopr.js"],
        include_str!("scriptlets/abort-on-property-read.js"),
    ),
    (
        "no-setTimeout-if.js",
        &[
            "nostif.js",
            "prevent-setTimeout.js",
            "setTimeout-defuser.js",
        ],
        include_str!("scriptlets/no-setTimeout-if.js"),
    ),
    (
        "json-prune.js",
        &[],
        include_str!("scriptlets/json-prune.js"),
    ),
];

fn resource(name: &str, aliases: &[&str], kind: MimeType, body: &str) -> Resource {
    let dependencies = match kind {
        MimeType::FnJavascript => Vec::new(),
        _ => vec![SHARED.to_owned()],
    };
    Resource {
        name: name.to_owned(),
        aliases: aliases.iter().map(|&alias| alias.to_owned()).collect(),
        kind: ResourceType::Mime(kind),
        content: STANDARD.encode(body),
        dependencies,
        permission: PermissionMask::default(),
    }
}

/// The scriptlets as engine resources, ready for `Engine::use_resources`.
pub fn resources() -> Vec<Resource> {
    let shared = include_str!("scriptlets/shared.js");
    let mut all = vec![resource(SHARED, &[], MimeType::FnJavascript, shared)];
    all.extend(SCRIPTLETS.map(|(name, aliases, body)| {
        resource(name, aliases, MimeType::ApplicationJavascript, body)
    }));
    all
}

/// The script for a page of `host`. A pane runs it in every frame, and another site's frame, such as a payment form,
/// must not get the rules of the page around it. The wrapper also keeps the functions out of the page's globals.
pub fn for_host(script: &str, host: &str) -> String {
    let host = serde_json::to_string(host).unwrap_or_default();
    format!("(() => {{\nif (location.hostname !== {host}) return;\n{script}\n}})();")
}

/// Percent-encodes quotes in the arguments of every `+js(...)` filter, as the lists do with other special characters.
/// The engine would take a quote for the start of a quoted argument and drop the filter when there is no second one.
pub fn encode_quotes(list: &str) -> String {
    let mut out = String::with_capacity(list.len());
    for line in list.split_inclusive('\n') {
        // Exceptions (`#@#+js(`) too, as the engine compares them with the filter letter by letter.
        match line.find("#+js(") {
            Some(start) => {
                let (sites, call) = line.split_at(start);
                out.push_str(sites);
                out.push_str(
                    &call
                        .replace('\'', "%27")
                        .replace('"', "%22")
                        .replace('`', "%60"),
                );
            }
            None => out.push_str(line),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use adblock::Engine;
    use adblock::lists::{FilterSet, ParseOptions};

    use super::*;

    /// What a page of example.test gets injected for these filters.
    fn injected(filters: &str) -> String {
        let mut set = FilterSet::new(false);
        set.add_filter_list(encode_quotes(filters), ParseOptions::default());
        let mut engine = Engine::new_with_filter_set(set);
        engine.use_resources(resources());
        engine
            .url_cosmetic_resources("https://example.test/watch")
            .injected_script
    }

    #[test]
    fn a_filter_calls_its_scriptlet_by_every_name_the_lists_use() {
        for (names, function) in [
            (&["set-constant", "set", "set.js"][..], "draggySetConstant"),
            (
                &["abort-on-property-read", "aopr", "aopr.js"],
                "draggyAbortOnPropertyRead",
            ),
            (
                &[
                    "no-setTimeout-if",
                    "nostif",
                    "nostif.js",
                    "prevent-setTimeout",
                    "setTimeout-defuser",
                ],
                "draggyNoSetTimeoutIf",
            ),
            (&["json-prune"], "draggyJsonPrune"),
        ] {
            for name in names {
                let script = injected(&format!("example.test##+js({name}, player.ads, %7B%7D)\n"));
                let call = format!("{function}(\"player.ads\", \"%7B%7D\")");
                assert!(script.contains(&call), "{name}: {script}");
                assert!(script.contains("function draggyScriptletTools()"), "{name}");
            }
        }
    }

    #[test]
    fn a_page_without_the_filter_gets_no_scriptlet() {
        assert!(injected("other.test##+js(json-prune, ads)\n").is_empty());
    }

    #[test]
    fn a_single_quote_in_an_argument_does_not_cost_the_filter() {
        let script = injected("example.test##+js(nostif, '0x)\n");
        assert!(
            script.contains("draggyNoSetTimeoutIf(\"%270x\")"),
            "{script}"
        );
        let script = injected("example.test##+js(set, a, '')\n");
        assert!(
            script.contains("draggySetConstant(\"a\", \"%27%27\")"),
            "{script}"
        );
    }

    #[test]
    fn an_exception_with_a_quote_still_switches_its_filter_off() {
        let filter = "example.test##+js(nostif, a'b)\n";
        assert!(!injected(filter).is_empty());
        let excepted = format!("{filter}example.test#@#+js(nostif, a'b)\n");
        assert!(injected(&excepted).is_empty());
    }

    #[test]
    fn a_page_script_asks_for_its_site() {
        let script = for_host("run();", "example.test");
        assert!(script.contains("if (location.hostname !== \"example.test\") return;\nrun();"));
    }
}
