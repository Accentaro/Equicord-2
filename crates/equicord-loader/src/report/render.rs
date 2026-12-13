use std::fmt::Write;

use serde_json::{Value, json};

use super::{Address, Affected, Counts, EVERY_PLUGIN, FeatureReport, Outcome, Pin, Progress, Report, Status};
use crate::features::Arch;

const SCHEMA: u64 = 1;
const MAX_TEXT_CHARS: usize = 300;
const MARKDOWN_SPECIAL: &[char] = &['\\', '`', '*', '_', '[', ']', '<', '>', '!', '|', '&', '#'];

fn arch(arch: Arch) -> &'static str {
    match arch {
        Arch::X64 => "x64",
        Arch::Arm64 => "arm64",
    }
}

fn hex(at: Option<usize>) -> Value {
    at.map_or(Value::Null, |at| Value::String(format!("{at:#x}")))
}

fn status_key(status: Status) -> &'static str {
    match status {
        Status::AsBefore => "as_before",
        Status::PinDiffers => "pin_differs",
        Status::NotPinned => "not_pinned",
        Status::Refused => "refused",
        Status::StillRefused => "still_refused",
        Status::Panicked => "panicked",
        Status::TimedOut => "timed_out",
        Status::NotRun => "not_run",
        Status::NotBuilt => "not_built",
    }
}

fn status_words(status: Status) -> &'static str {
    match status {
        Status::AsBefore => "as before",
        Status::PinDiffers => "pin differs",
        Status::NotPinned => "not pinned",
        Status::Refused => "refused",
        Status::StillRefused => "still refused",
        Status::Panicked => "panicked",
        Status::TimedOut => "timed out",
        Status::NotRun => "not run",
        Status::NotBuilt => "not built",
    }
}

fn counts_json(counts: &Counts) -> Value {
    Value::Object(
        counts
            .by_status()
            .into_iter()
            .map(|(status, count)| (status_key(status).to_owned(), json!(count)))
            .collect(),
    )
}

fn plugins_json(plugins: &Affected) -> Value {
    match plugins {
        Affected::Every => json!(EVERY_PLUGIN),
        Affected::Only(names) => json!(names),
    }
}

fn address_json(address: &Address) -> Value {
    let (pin, pinned) = match &address.pin {
        Pin::Same => ("same", hex(address.rva)),
        Pin::Differs(pinned) => ("differs", hex(*pinned)),
        Pin::Missing => ("missing", Value::Null),
        Pin::Unparsable(text) => ("unparsable", json!(text)),
        Pin::NotPinned => ("not_pinned", Value::Null),
    };
    json!({ "name": address.name, "rva": hex(address.rva), "pin": pin, "pinned": pinned })
}

fn refusal(outcome: &Outcome) -> Option<&str> {
    match outcome {
        Outcome::Refused(text)
        | Outcome::StillRefused(text)
        | Outcome::Panicked(text)
        | Outcome::NotRun(text)
        | Outcome::NotBuilt(text) => Some(text),
        Outcome::Found(_) | Outcome::TimedOut => None,
    }
}

fn feature_json(feature: &FeatureReport) -> Value {
    let addresses: Vec<Value> = match &feature.outcome {
        Outcome::Found(addresses) => addresses.iter().map(address_json).collect(),
        Outcome::Refused(_)
        | Outcome::StillRefused(_)
        | Outcome::Panicked(_)
        | Outcome::TimedOut
        | Outcome::NotRun(_)
        | Outcome::NotBuilt(_) => Vec::new(),
    };
    json!({
        "name": feature.name,
        "status": status_key(feature.outcome.status()),
        "plugins": plugins_json(&feature.plugins),
        "addresses": addresses,
        "refusal": refusal(&feature.outcome),
    })
}

/// The report as pretty JSON with sorted keys, ending in a newline.
pub fn json(report: &Report) -> String {
    let platforms: serde_json::Map<String, Value> = report
        .platforms
        .iter()
        .map(|(platform, run)| {
            let value = match run {
                Progress::NotRun => json!({ "status": "not_run" }),
                Progress::Pending => json!({ "status": "pending" }),
                Progress::Failed(error) => json!({ "status": "failed", "error": error }),
                Progress::Ran(ran) => json!({
                    "status": "ran",
                    "version": ran.version,
                    "build": ran.build,
                    "arch": arch(ran.arch),
                    "pins": ran.pins,
                    "features": ran.features.iter().map(feature_json).collect::<Vec<_>>(),
                }),
            };
            (platform.name().to_owned(), value)
        })
        .collect();
    let broken: serde_json::Map<String, Value> = report
        .broken_plugins()
        .into_iter()
        .map(|(name, broken)| {
            let platforms: Vec<&str> = broken.platforms.iter().map(|platform| platform.name()).collect();
            (name, json!({ "platforms": platforms, "features": broken.features }))
        })
        .collect();
    let document = json!({
        "schema": SCHEMA,
        "host": { "os": report.host.platform.name(), "arch": arch(report.host.arch) },
        "summary": { "counts": counts_json(&report.counts()), "broken_plugins": broken },
        "platforms": platforms,
    });
    let mut text = serde_json::to_string_pretty(&document).expect("a JSON value always serializes");
    text.push('\n');
    text
}

fn text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_TEXT_CHARS * 2));
    for (index, char) in raw.chars().enumerate() {
        if index == MAX_TEXT_CHARS {
            out.push_str("...");
            break;
        }
        match char {
            '\r' | '\n' => out.push(' '),
            special if MARKDOWN_SPECIAL.contains(&special) => {
                out.push('\\');
                out.push(special);
            }
            other => out.push(other),
        }
    }
    out
}

fn plugin_name(name: &str) -> String {
    if name == EVERY_PLUGIN {
        "Every plugin".to_owned()
    } else {
        text(name)
    }
}

/// The top of the Markdown report: one row per platform and the plugins that broke.
pub fn summary(report: &Report) -> String {
    let statuses = Counts::default().by_status();
    let mut out = String::from("| Platform | Version | Build | Pins from |");
    for (status, _) in statuses {
        let words = status_words(status);
        let _ = write!(out, " {}{} |", words[..1].to_uppercase(), &words[1..]);
    }
    let _ = writeln!(out, "\n|---|---|---|---|{}", "---:|".repeat(statuses.len()));
    let empty = " |".repeat(statuses.len() + 2);
    for (platform, run) in &report.platforms {
        let ran = match run {
            Progress::Ran(ran) => ran,
            Progress::NotRun => {
                let _ = writeln!(out, "| {} | Not run. |{empty}", platform.name());
                continue;
            }
            Progress::Pending => {
                let _ = writeln!(out, "| {} | Pending. |{empty}", platform.name());
                continue;
            }
            Progress::Failed(error) => {
                let _ = writeln!(out, "| {} | Failed: {} |{empty}", platform.name(), text(error));
                continue;
            }
        };
        let _ = write!(
            out,
            "| {} | {} | {} | {} |",
            platform.name(),
            text(ran.version.as_deref().unwrap_or("unknown")),
            text(&ran.build),
            text(ran.pins.as_deref().unwrap_or("none")),
        );
        for (_, count) in Counts::of(&ran.features).by_status() {
            let _ = write!(out, " {count} |");
        }
        out.push('\n');
    }
    let broken = report.broken_plugins();
    if broken.is_empty() {
        out.push_str("\nNo feature in the report breaks a plugin.\n");
        return out;
    }
    let _ = writeln!(out, "\nBroken plugins ({}):\n", broken.len());
    for (name, broken) in broken {
        let platforms: Vec<&str> = broken.platforms.iter().map(|platform| platform.name()).collect();
        let features: Vec<String> = broken.features.iter().map(|feature| text(feature)).collect();
        let _ = writeln!(
            out,
            "- {} on {}, through {}.",
            plugin_name(&name),
            platforms.join(", "),
            features.join(", ")
        );
    }
    out
}

fn addresses_cell(outcome: &Outcome) -> String {
    let Outcome::Found(addresses) = outcome else {
        return String::new();
    };
    let joined = addresses
        .iter()
        .map(|address| {
            let at = address.rva.map_or("none".to_owned(), |rva| format!("{rva:#x}"));
            match &address.pin {
                Pin::Differs(pinned) => format!(
                    "{} {at} (pinned {})",
                    address.name,
                    pinned.map_or("none".to_owned(), |pinned| format!("{pinned:#x}"))
                ),
                Pin::Missing => format!("{} {at} (not in the pins)", address.name),
                Pin::Unparsable(pinned) => format!("{} {at} (pinned {pinned}, which does not parse)", address.name),
                Pin::Same | Pin::NotPinned => format!("{} {at}", address.name),
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    text(&joined)
}

fn plugins_cell(plugins: &Affected) -> String {
    match plugins {
        Affected::Every => "every plugin".to_owned(),
        Affected::Only(names) if names.len() <= 3 => names.iter().map(|name| text(name)).collect::<Vec<_>>().join(", "),
        Affected::Only(names) => format!("{} plugins", names.len()),
    }
}

/// The whole report as Markdown, for the CI job summary.
pub fn markdown(report: &Report) -> String {
    let mut out = format!(
        "# Locator report\n\nLocators ran on a {} {} host.\n\n## Summary\n\n{}",
        report.host.platform.name(),
        arch(report.host.arch),
        summary(report)
    );
    for (platform, run) in &report.platforms {
        let ran = match run {
            Progress::Ran(ran) => ran,
            Progress::NotRun | Progress::Pending | Progress::Failed(_) => continue,
        };
        let _ = write!(
            out,
            "\n## {} {}\n\n| Feature | Status | Addresses | Plugins |\n|---|---|---|---|\n",
            platform.name(),
            arch(ran.arch)
        );
        for feature in &ran.features {
            let status = match refusal(&feature.outcome) {
                Some(refusal) => format!("{}: {}", status_words(feature.outcome.status()), text(refusal)),
                None => status_words(feature.outcome.status()).to_owned(),
            };
            let _ = writeln!(
                out,
                "| {} | {status} | {} | {} |",
                text(&feature.name),
                addresses_cell(&feature.outcome),
                plugins_cell(&feature.plugins)
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::{Address, Affected, FeatureReport, Outcome, Pin, Progress, Ran, Report};
    use super::{json, markdown};
    use crate::features::{Arch, Platform, Target};

    fn only(names: &[&str]) -> Affected {
        Affected::Only(names.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>())
    }

    fn sample() -> Report {
        let address = |name: &str, rva, pin| Address {
            name: name.to_owned(),
            rva,
            pin,
        };
        Report {
            host: Target {
                platform: Platform::Windows,
                arch: Arch::X64,
            },
            platforms: vec![
                (
                    Platform::Windows,
                    Progress::Ran(Ran {
                        version: Some("9.9.1".to_owned()),
                        build: "aaaa-bbbb-cccc".to_owned(),
                        arch: Arch::X64,
                        pins: Some("aaaa-bbbb-0000".to_owned()),
                        features: vec![
                            FeatureReport {
                                name: "alpha".to_owned(),
                                plugins: Affected::Every,
                                outcome: Outcome::Found(vec![address("entry", Some(0x1000), Pin::Same)]),
                            },
                            FeatureReport {
                                name: "beta".to_owned(),
                                plugins: only(&["Beta"]),
                                outcome: Outcome::Found(vec![
                                    address("first", Some(0x2000), Pin::Differs(Some(0x2100))),
                                    address("second", None, Pin::Same),
                                    address("third", Some(0x2200), Pin::Missing),
                                ]),
                            },
                            FeatureReport {
                                name: "gamma".to_owned(),
                                plugins: only(&["Gamma", "Shared"]),
                                outcome: Outcome::Refused("anchor [x](y) not `unique` | <img src=a> !\\".to_owned()),
                            },
                            FeatureReport {
                                name: "kappa".to_owned(),
                                plugins: only(&["Kappa"]),
                                outcome: Outcome::StillRefused("init not unique (0 matches)".to_owned()),
                            },
                            FeatureReport {
                                name: "lambda".to_owned(),
                                plugins: only(&["Lambda"]),
                                outcome: Outcome::Found(vec![address(
                                    "entry",
                                    Some(0x50),
                                    Pin::Unparsable("5".to_owned()),
                                )]),
                            },
                            FeatureReport {
                                name: "omega".to_owned(),
                                plugins: only(&["Shared"]),
                                outcome: Outcome::Panicked("index out of bounds".to_owned()),
                            },
                        ],
                    }),
                ),
                (Platform::Linux, Progress::Pending),
                (
                    Platform::Macos,
                    Progress::Ran(Ran {
                        version: None,
                        build: "dddd".to_owned(),
                        arch: Arch::Arm64,
                        pins: None,
                        features: vec![
                            FeatureReport {
                                name: "delta".to_owned(),
                                plugins: only(&["A", "B", "C", "D"]),
                                outcome: Outcome::Found(vec![
                                    address("hook", Some(0x30), Pin::NotPinned),
                                    address("tail", Some(0x40), Pin::Same),
                                ]),
                            },
                            FeatureReport {
                                name: "gamma".to_owned(),
                                plugins: only(&["Gamma", "Shared"]),
                                outcome: Outcome::TimedOut,
                            },
                            FeatureReport {
                                name: "late".to_owned(),
                                plugins: only(&["Late"]),
                                outcome: Outcome::NotRun(
                                    "The platform's time budget was spent before this locator ran.".to_owned(),
                                ),
                            },
                            FeatureReport {
                                name: "zeta".to_owned(),
                                plugins: only(&[]),
                                outcome: Outcome::NotBuilt("It is built only on arm64 hosts.".to_owned()),
                            },
                        ],
                    }),
                ),
            ],
        }
    }

    #[test]
    fn json_has_the_documented_shape() {
        let expected = r#"{
  "host": {
    "arch": "x64",
    "os": "windows"
  },
  "platforms": {
    "linux": {
      "status": "pending"
    },
    "macos": {
      "arch": "arm64",
      "build": "dddd",
      "features": [
        {
          "addresses": [
            {
              "name": "hook",
              "pin": "not_pinned",
              "pinned": null,
              "rva": "0x30"
            },
            {
              "name": "tail",
              "pin": "same",
              "pinned": "0x40",
              "rva": "0x40"
            }
          ],
          "name": "delta",
          "plugins": [
            "A",
            "B",
            "C",
            "D"
          ],
          "refusal": null,
          "status": "not_pinned"
        },
        {
          "addresses": [],
          "name": "gamma",
          "plugins": [
            "Gamma",
            "Shared"
          ],
          "refusal": null,
          "status": "timed_out"
        },
        {
          "addresses": [],
          "name": "late",
          "plugins": [
            "Late"
          ],
          "refusal": "The platform's time budget was spent before this locator ran.",
          "status": "not_run"
        },
        {
          "addresses": [],
          "name": "zeta",
          "plugins": [],
          "refusal": "It is built only on arm64 hosts.",
          "status": "not_built"
        }
      ],
      "pins": null,
      "status": "ran",
      "version": null
    },
    "windows": {
      "arch": "x64",
      "build": "aaaa-bbbb-cccc",
      "features": [
        {
          "addresses": [
            {
              "name": "entry",
              "pin": "same",
              "pinned": "0x1000",
              "rva": "0x1000"
            }
          ],
          "name": "alpha",
          "plugins": "*",
          "refusal": null,
          "status": "as_before"
        },
        {
          "addresses": [
            {
              "name": "first",
              "pin": "differs",
              "pinned": "0x2100",
              "rva": "0x2000"
            },
            {
              "name": "second",
              "pin": "same",
              "pinned": null,
              "rva": null
            },
            {
              "name": "third",
              "pin": "missing",
              "pinned": null,
              "rva": "0x2200"
            }
          ],
          "name": "beta",
          "plugins": [
            "Beta"
          ],
          "refusal": null,
          "status": "pin_differs"
        },
        {
          "addresses": [],
          "name": "gamma",
          "plugins": [
            "Gamma",
            "Shared"
          ],
          "refusal": "anchor [x](y) not `unique` | <img src=a> !\\",
          "status": "refused"
        },
        {
          "addresses": [],
          "name": "kappa",
          "plugins": [
            "Kappa"
          ],
          "refusal": "init not unique (0 matches)",
          "status": "still_refused"
        },
        {
          "addresses": [
            {
              "name": "entry",
              "pin": "unparsable",
              "pinned": "5",
              "rva": "0x50"
            }
          ],
          "name": "lambda",
          "plugins": [
            "Lambda"
          ],
          "refusal": null,
          "status": "pin_differs"
        },
        {
          "addresses": [],
          "name": "omega",
          "plugins": [
            "Shared"
          ],
          "refusal": "index out of bounds",
          "status": "panicked"
        }
      ],
      "pins": "aaaa-bbbb-0000",
      "status": "ran",
      "version": "9.9.1"
    }
  },
  "schema": 1,
  "summary": {
    "broken_plugins": {
      "Gamma": {
        "features": [
          "gamma"
        ],
        "platforms": [
          "windows",
          "macos"
        ]
      },
      "Kappa": {
        "features": [
          "kappa"
        ],
        "platforms": [
          "windows"
        ]
      },
      "Shared": {
        "features": [
          "gamma",
          "omega"
        ],
        "platforms": [
          "windows",
          "macos"
        ]
      }
    },
    "counts": {
      "as_before": 1,
      "not_built": 1,
      "not_pinned": 1,
      "not_run": 1,
      "panicked": 1,
      "pin_differs": 2,
      "refused": 1,
      "still_refused": 1,
      "timed_out": 1
    }
  }
}
"#;
        assert_eq!(json(&sample()), expected);
    }

    #[test]
    fn markdown_puts_the_summary_first() {
        let expected = "# Locator report

Locators ran on a windows x64 host.

## Summary

| Platform | Version | Build | Pins from | As before | Pin differs | Not pinned | Refused | Still refused | Panicked | Timed out | Not run | Not built |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| windows | 9.9.1 | aaaa-bbbb-cccc | aaaa-bbbb-0000 | 1 | 2 | 0 | 1 | 1 | 1 | 0 | 0 | 0 |
| linux | Pending. | | | | | | | | | | | |
| macos | unknown | dddd | none | 0 | 0 | 1 | 0 | 0 | 0 | 1 | 1 | 1 |

Broken plugins (3):

- Gamma on windows, macos, through gamma.
- Kappa on windows, through kappa.
- Shared on windows, macos, through gamma, omega.

## windows x64

| Feature | Status | Addresses | Plugins |
|---|---|---|---|
| alpha | as before | entry 0x1000 | every plugin |
| beta | pin differs | first 0x2000 (pinned 0x2100), second none, third 0x2200 (not in the pins) | Beta |
| gamma | refused: anchor \\[x\\](y) not \\`unique\\` \\| \\<img src=a\\> \\!\\\\ |  | Gamma, Shared |
| kappa | still refused: init not unique (0 matches) |  | Kappa |
| lambda | pin differs | entry 0x50 (pinned 5, which does not parse) | Lambda |
| omega | panicked: index out of bounds |  | Shared |

## macos arm64

| Feature | Status | Addresses | Plugins |
|---|---|---|---|
| delta | not pinned | hook 0x30, tail 0x40 | 4 plugins |
| gamma | timed out |  | Gamma, Shared |
| late | not run: The platform's time budget was spent before this locator ran. |  | Late |
| zeta | not built: It is built only on arm64 hosts. |  |  |
";
        assert_eq!(markdown(&sample()), expected);
    }

    #[test]
    fn long_text_is_cut_and_markup_is_escaped() {
        let long = "a".repeat(400);
        assert_eq!(super::text(&long), format!("{}...", "a".repeat(300)));
        assert_eq!(super::text("![x](y)\n<b>"), "\\!\\[x\\](y) \\<b\\>");
    }

    #[test]
    fn a_report_where_nothing_ran_says_so() {
        let report = Report {
            host: Target {
                platform: Platform::Linux,
                arch: Arch::X64,
            },
            platforms: vec![
                (Platform::Windows, Progress::NotRun),
                (Platform::Linux, Progress::NotRun),
                (
                    Platform::Macos,
                    Progress::Failed("EQUICORD_TEST_MACHO holds a linux image, not a macos one.".to_owned()),
                ),
            ],
        };
        let expected = "# Locator report

Locators ran on a linux x64 host.

## Summary

| Platform | Version | Build | Pins from | As before | Pin differs | Not pinned | Refused | Still refused | Panicked | Timed out | Not run | Not built |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| windows | Not run. | | | | | | | | | | | |
| linux | Not run. | | | | | | | | | | | |
| macos | Failed: EQUICORD\\_TEST\\_MACHO holds a linux image, not a macos one. | | | | | | | | | | | |

No feature in the report breaks a plugin.
";
        assert_eq!(markdown(&report), expected);
        let json = json(&report);
        assert!(json.contains("\"linux\": {\n      \"status\": \"not_run\"\n    }"));
        assert!(json.contains(
            "\"macos\": {\n      \"error\": \"EQUICORD_TEST_MACHO holds a linux image, not a macos one.\",\n      \"status\": \"failed\"\n    }"
        ));
    }
}
