//! The locator report: runs the locator of every feature in the attach list (see `features`) against a
//! Phoenix image per platform and says what each found, what it refused and how that compares with the pins
//! of the last build. What locates outside that list is not in the report.
//!
//! Run it with `just report <folder>` and the images in `EQUICORD_TEST_PE`, `EQUICORD_TEST_ELF` and
//! `EQUICORD_TEST_MACHO`. A platform with no image is reported as not run. It writes `locator-report.json`
//! and `locator-report.md` into the folder. A platform that cannot run (its image cannot be read or is of
//! another platform, its pins cannot be read, a built-in plugin does not parse) is reported as failed and the
//! next one runs. The run fails at the end when a platform failed or a file could not be written. With
//! `EQUICORD_REPORT_STRICT=1` it also fails on a change against the pins: an address that differs from its
//! pin, a returned name the feature's pins do not hold, a new refusal, a
//! panic, a locator that ran out of time or one the budget left unrun. A refusal where the feature's own pins
//! record that nothing was found is still refused, not a change.
//!
//! A feature's addresses are judged against the pins its locator test writes under `<feature>`. That test pins
//! every name the report returns, so the usual `EQUICORD_UPDATE_PINS=1` run writes them. A name pinned
//! under the feature that the report does not return (a helper address only the test checks) is not judged.
//!
//! The platforms run at the same time, each on its own thread, so all three images and their index tables are
//! in memory at once. Each platform gets an equal share of the machine's cores (at least one) and runs that
//! many locators side by side, each on its own thread for at most `LOCATE_LIMIT` (120 s). The locators and
//! the declared patches of one platform share `PLATFORM_BUDGET` (10 minutes). One that times out under what
//! is left of it is reported as not run with that reason, and once it is spent the rest are reported as not
//! run. Reading the image comes before the budget and has no time limit. Building its index tables comes
//! next, one thread per table, also outside the budget, with `LOCATE_LIMIT`. A thread that ran out of time is
//! left running and keeps its platform's image until it ends. Both files are written before the platforms
//! start and again as each one ends, with the platforms still running marked pending, so a run that is killed
//! leaves what it found so far.
//!
//! The JSON (schema 1) is one object:
//!
//! - `schema`: 1.
//! - `host`: `{ "os", "arch" }`, the machine the locators ran on. Locators for another architecture are not
//!   built there and say `not_built`.
//! - `summary`: `{ "counts", "broken_plugins" }`. `counts` has one number per feature status over every
//!   platform that ran. `broken_plugins` maps each plugin a refused, panicked or timed out feature affects to
//!   `{ "platforms", "features" }`, with `"*"` standing for every plugin.
//! - `platforms`: `windows`, `linux` and `macos`, each `{ "status": "not_run" }`, `{ "status": "pending" }`,
//!   `{ "status": "failed", "error" }` or `{ "status": "ran", "version", "build", "arch", "pins",
//!   "features" }`. `version` is the folder above `files` in the image path or null, `pins` the build whose
//!   pins were compared or null.
//! - Each feature is `{ "name", "status", "plugins", "addresses", "refusal" }`. `status` is `as_before`,
//!   `pin_differs`, `not_pinned`, `refused`, `still_refused`, `panicked`, `timed_out`, `not_run` or
//!   `not_built`. `plugins` is `"*"` or the sorted plugin names. Each address is `{ "name", "rva", "pin",
//!   "pinned" }`, `rva` as hex text or null when install leaves that part out, `pin` one of `same`,
//!   `differs`, `missing` (returned, but the feature's pins do not hold it, also when the build's own pin
//!   file has no line for the feature), `unparsable` or `not_pinned` (another build's pins, or none, have
//!   no line for the feature), and `pinned` the pinned value as text or null. A feature is
//!   `as_before` only when every address is `same`, `pin_differs` when any differs, is missing or is
//!   unparsable, else
//!   `not_pinned`. `refusal` is the locator's own text, the panic message, why the locator did not run or
//!   is not built on this host, else null.
//! - A declared patch that a locator test pins is named as that test pins it (`declared.gate_skip`, address
//!   `site`). Every other declared patch is `declared.<plugin>`, the plugin name in snake case, with addresses
//!   `patch.<index>`.

mod render;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::bridge::{Builtin, builtins};
use crate::features::{self, Arch, Feature, Found, Located, Missed, Platform, Plugins, Target};
use crate::patches::declared;
use crate::utils::image::Image;
use crate::utils::pins::{self, PinError, Snapshot};

const LOCATE_LIMIT: Duration = Duration::from_secs(120);
const PLATFORM_BUDGET: Duration = Duration::from_secs(10 * 60);
const PLATFORMS: [Platform; 3] = [Platform::Windows, Platform::Linux, Platform::Macos];
const BUDGET_SPENT: &str = "The platform's time budget was spent before this locator ran.";
const BUDGET_CUT: &str = "It timed out under what was left of the platform's time budget.";

const OUTPUT: &str = "EQUICORD_REPORT";
const STRICT: &str = "EQUICORD_REPORT_STRICT";
const JSON_FILE: &str = "locator-report.json";
const MARKDOWN_FILE: &str = "locator-report.md";

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    host: Target,
    platforms: Vec<(Platform, Progress)>,
}

#[derive(Debug, PartialEq, Eq)]
enum Progress {
    NotRun,
    Pending,
    Failed(String),
    Ran(Ran),
}

#[derive(Debug, PartialEq, Eq)]
struct Ran {
    version: Option<String>,
    build: String,
    arch: Arch,
    pins: Option<String>,
    features: Vec<FeatureReport>,
}

#[derive(Debug, PartialEq, Eq)]
struct FeatureReport {
    name: String,
    plugins: Affected,
    outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Affected {
    Every,
    Only(BTreeSet<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Found(Vec<Address>),
    Refused(String),
    StillRefused(String),
    Panicked(String),
    TimedOut,
    NotRun(String),
    NotBuilt(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    name: String,
    rva: Option<usize>,
    pin: Pin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pin {
    Same,
    Differs(Option<usize>),
    Missing,
    Unparsable(String),
    NotPinned,
}

type Answer = Result<Vec<(String, Option<usize>)>, Outcome>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    AsBefore,
    PinDiffers,
    NotPinned,
    Refused,
    StillRefused,
    Panicked,
    TimedOut,
    NotRun,
    NotBuilt,
}

impl Status {
    fn broken(self) -> bool {
        match self {
            Status::Refused | Status::StillRefused | Status::Panicked | Status::TimedOut => true,
            Status::AsBefore | Status::PinDiffers | Status::NotPinned | Status::NotRun | Status::NotBuilt => false,
        }
    }

    fn changed(self) -> bool {
        match self {
            Status::PinDiffers | Status::Refused | Status::Panicked | Status::TimedOut | Status::NotRun => true,
            Status::AsBefore | Status::NotPinned | Status::StillRefused | Status::NotBuilt => false,
        }
    }
}

impl Outcome {
    fn status(&self) -> Status {
        match self {
            Outcome::Found(addresses)
                if addresses
                    .iter()
                    .any(|address| matches!(address.pin, Pin::Differs(_) | Pin::Missing | Pin::Unparsable(_))) =>
            {
                Status::PinDiffers
            }
            Outcome::Found(addresses)
                if addresses.is_empty() || addresses.iter().any(|address| address.pin == Pin::NotPinned) =>
            {
                Status::NotPinned
            }
            Outcome::Found(_) => Status::AsBefore,
            Outcome::Refused(_) => Status::Refused,
            Outcome::StillRefused(_) => Status::StillRefused,
            Outcome::Panicked(_) => Status::Panicked,
            Outcome::TimedOut => Status::TimedOut,
            Outcome::NotRun(_) => Status::NotRun,
            Outcome::NotBuilt(_) => Status::NotBuilt,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    as_before: usize,
    pin_differs: usize,
    not_pinned: usize,
    refused: usize,
    still_refused: usize,
    panicked: usize,
    timed_out: usize,
    not_run: usize,
    not_built: usize,
}

impl Counts {
    fn add(&mut self, status: Status) {
        let count = match status {
            Status::AsBefore => &mut self.as_before,
            Status::PinDiffers => &mut self.pin_differs,
            Status::NotPinned => &mut self.not_pinned,
            Status::Refused => &mut self.refused,
            Status::StillRefused => &mut self.still_refused,
            Status::Panicked => &mut self.panicked,
            Status::TimedOut => &mut self.timed_out,
            Status::NotRun => &mut self.not_run,
            Status::NotBuilt => &mut self.not_built,
        };
        *count += 1;
    }

    fn by_status(&self) -> [(Status, usize); 9] {
        let &Counts {
            as_before,
            pin_differs,
            not_pinned,
            refused,
            still_refused,
            panicked,
            timed_out,
            not_run,
            not_built,
        } = self;
        [
            (Status::AsBefore, as_before),
            (Status::PinDiffers, pin_differs),
            (Status::NotPinned, not_pinned),
            (Status::Refused, refused),
            (Status::StillRefused, still_refused),
            (Status::Panicked, panicked),
            (Status::TimedOut, timed_out),
            (Status::NotRun, not_run),
            (Status::NotBuilt, not_built),
        ]
    }

    fn of<'a>(features: impl IntoIterator<Item = &'a FeatureReport>) -> Counts {
        let mut counts = Counts::default();
        for feature in features {
            counts.add(feature.outcome.status());
        }
        counts
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Broken {
    platforms: BTreeSet<Platform>,
    features: BTreeSet<String>,
}

const EVERY_PLUGIN: &str = "*";

impl Report {
    fn ran(&self) -> impl Iterator<Item = (Platform, &Ran)> {
        self.platforms.iter().filter_map(|(platform, run)| match run {
            Progress::Ran(ran) => Some((*platform, ran)),
            Progress::NotRun | Progress::Pending | Progress::Failed(_) => None,
        })
    }

    fn failed(&self) -> impl Iterator<Item = (Platform, &str)> {
        self.platforms.iter().filter_map(|(platform, run)| match run {
            Progress::Failed(error) => Some((*platform, error.as_str())),
            Progress::NotRun | Progress::Pending | Progress::Ran(_) => None,
        })
    }

    fn counts(&self) -> Counts {
        Counts::of(self.ran().flat_map(|(_, ran)| &ran.features))
    }

    fn changed(&self) -> usize {
        self.ran()
            .flat_map(|(_, ran)| &ran.features)
            .filter(|feature| feature.outcome.status().changed())
            .count()
    }

    fn broken_plugins(&self) -> BTreeMap<String, Broken> {
        let mut broken: BTreeMap<String, Broken> = BTreeMap::new();
        for (platform, ran) in self.ran() {
            for feature in ran.features.iter().filter(|feature| feature.outcome.status().broken()) {
                let names = match &feature.plugins {
                    Affected::Every => vec![EVERY_PLUGIN.to_owned()],
                    Affected::Only(names) => names.iter().cloned().collect(),
                };
                for name in names {
                    let entry = broken.entry(name).or_default();
                    entry.platforms.insert(platform);
                    entry.features.insert(feature.name.clone());
                }
            }
        }
        broken
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Stopped {
    Panicked(String),
    TimedOut,
}

impl From<Stopped> for Outcome {
    fn from(stopped: Stopped) -> Outcome {
        match stopped {
            Stopped::Panicked(message) => Outcome::Panicked(message),
            Stopped::TimedOut => Outcome::TimedOut,
        }
    }
}

fn guarded<T: Send + 'static>(
    name: &str,
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Stopped> {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(format!("report {name}"))
        .spawn(move || {
            let _ = sender.send(catch_unwind(AssertUnwindSafe(work)));
        });
    if let Err(error) = spawned {
        return Err(Stopped::Panicked(format!("The locator thread did not start: {error}.")));
    }
    match receiver.recv_timeout(limit) {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(panic)) => Err(Stopped::Panicked(panic_message(panic.as_ref()))),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(Stopped::TimedOut),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(Stopped::Panicked(
            "The locator thread ended without an answer.".to_owned(),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limit {
    Own(Duration),
    Budget(Duration),
}

impl Limit {
    fn duration(self) -> Duration {
        match self {
            Limit::Own(limit) | Limit::Budget(limit) => limit,
        }
    }
}

fn side_by_side<T: Sync, R: Send>(
    workers: NonZeroUsize,
    items: &[T],
    work: impl Fn(&T) -> R + Sync,
) -> std::io::Result<Vec<R>> {
    let (next, work) = (&AtomicUsize::new(0), &work);
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        let mut started = Vec::new();
        let mut refused = None;
        for _ in 0..workers.get().min(items.len()) {
            let sender = sender.clone();
            let spawned = std::thread::Builder::new()
                .name("report worker".to_owned())
                .spawn_scoped(scope, move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            return;
                        };
                        let _ = sender.send((index, work(item)));
                    }
                });
            match spawned {
                Ok(worker) => started.push(worker),
                Err(error) => refused = Some(error),
            }
        }
        drop(sender);
        if let (true, Some(error)) = (started.is_empty(), refused) {
            return Err(error);
        }
        let done = receiver.into_iter().collect();
        for worker in started {
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Ok(done)
    })?;
    done.sort_unstable_by_key(|(index, _)| *index);
    Ok(done.into_iter().map(|(_, result)| result).collect())
}

fn run_before(deadline: Instant, name: &str, locate: impl FnOnce() -> Located + Send + 'static) -> Answer {
    match time_left(deadline) {
        Some(limit) => run_one(name, limit, locate),
        None => Err(Outcome::NotRun(BUDGET_SPENT.to_owned())),
    }
}

fn stopped(stopped: Stopped, limit: Limit) -> Outcome {
    match (stopped, limit) {
        (Stopped::TimedOut, Limit::Budget(_)) => Outcome::NotRun(BUDGET_CUT.to_owned()),
        (stopped, Limit::Own(_) | Limit::Budget(_)) => stopped.into(),
    }
}

fn run_one(name: &str, limit: Limit, locate: impl FnOnce() -> Located + Send + 'static) -> Answer {
    match guarded(name, limit.duration(), locate) {
        Ok(Ok(found)) => Ok(found
            .into_iter()
            .map(|Found { name, at }| (name.to_owned(), at))
            .collect()),
        Ok(Err(Missed::Refused(refusal))) => Err(Outcome::Refused(refusal)),
        Ok(Err(Missed::NotBuilt(reason))) => Err(Outcome::NotBuilt(reason.to_owned())),
        Err(cut) => Err(stopped(cut, limit)),
    }
}

fn time_left(deadline: Instant) -> Option<Limit> {
    match deadline.saturating_duration_since(Instant::now()) {
        left if left.is_zero() => None,
        left if left < LOCATE_LIMIT => Some(Limit::Budget(left)),
        _ => Some(Limit::Own(LOCATE_LIMIT)),
    }
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "The locator panicked without a message.".to_owned())
}

fn identifier(char: char) -> bool {
    char.is_ascii_alphanumeric() || char == '_' || char == '$'
}

fn mentions(code: &str, path: &str) -> bool {
    code.match_indices(path).any(|(at, _)| {
        !code[..at].ends_with(|char: char| identifier(char) || char == '.')
            && !code[at + path.len()..].starts_with(identifier)
    })
}

fn uses(code: &str, taken: &BTreeSet<&str>, needle: &str) -> bool {
    if needle.contains(':') {
        return code.contains(&format!("\"{needle}\""));
    }
    let through_taken = match needle.split_once('.') {
        Some((root, _)) => taken.contains(root) && code.contains(needle),
        None => taken.contains(needle),
    };
    through_taken || mentions(code, &format!("equicord.{needle}"))
}

fn taken_from_equicord(code: &str) -> BTreeSet<&str> {
    code.match_indices("} = equicord;")
        .filter_map(|(end, _)| {
            let start = code[..end].rfind('{')?;
            Some(&code[start + 1..end])
        })
        .flat_map(|names| names.split(','))
        .filter_map(|name| name.split(':').next().map(str::trim).filter(|name| !name.is_empty()))
        .collect()
}

fn affected(plugins: &Plugins, bundles: &[(&Builtin, BTreeSet<&str>)]) -> Affected {
    match plugins {
        Plugins::Core => Affected::Every,
        Plugins::Named(names) => Affected::Only(names.iter().map(|name| (*name).to_owned()).collect()),
        Plugins::Using(needles) => Affected::Only(
            bundles
                .iter()
                .filter(|(builtin, taken)| needles.iter().any(|needle| uses(builtin.code, taken, needle)))
                .map(|(builtin, _)| builtin.name.clone())
                .collect(),
        ),
    }
}

fn plugins_by_feature(builtins: &[Builtin]) -> BTreeMap<&'static str, Affected> {
    let bundles: Vec<(&Builtin, BTreeSet<&str>)> = builtins
        .iter()
        .map(|builtin| (builtin, taken_from_equicord(builtin.code)))
        .collect();
    features::all()
        .map(|feature| (feature.name, affected(&feature.report.plugins, &bundles)))
        .chain(
            features::GATED
                .into_iter()
                .map(|gated| (gated.name, affected(&gated.plugins, &bundles))),
        )
        .collect()
}

fn pin(pins: &Snapshot, name: &str, rva: Option<usize>) -> Pin {
    match pins.get::<Option<pins::Address>>(name) {
        Ok(pinned) if pinned.map(|pinned| pinned.0) == rva => Pin::Same,
        Ok(pinned) => Pin::Differs(pinned.map(|pinned| pinned.0)),
        Err(PinError::Missing { .. }) => Pin::Missing,
        Err(PinError::Unparsable { text, .. }) => Pin::Unparsable(text),
        Err(error) => Pin::Unparsable(error.to_string()),
    }
}

fn found_nothing_before(pins: &Snapshot, feature: &str) -> bool {
    let mut pinned = pins.under(feature).peekable();
    pinned.peek().is_some() && pinned.all(|(_, text)| text == pins::ABSENT)
}

#[derive(Clone, Copy)]
enum Against<'a> {
    Nothing,
    OwnBuild(&'a Snapshot),
    OtherBuild(&'a Snapshot),
}

impl<'a> Against<'a> {
    fn snapshot(self) -> Option<&'a Snapshot> {
        match self {
            Against::Nothing => None,
            Against::OwnBuild(pins) | Against::OtherBuild(pins) => Some(pins),
        }
    }
}

fn compare(answer: Answer, against: Against, feature: &str) -> Outcome {
    let pins = against.snapshot();
    let found = match answer {
        Ok(found) => found,
        Err(Outcome::Refused(text)) if pins.is_some_and(|pins| found_nothing_before(pins, feature)) => {
            return Outcome::StillRefused(text);
        }
        Err(other) => return other,
    };
    let pinned = match against {
        Against::Nothing => None,
        Against::OtherBuild(pins) if pins.under(feature).next().is_none() => None,
        Against::OwnBuild(pins) | Against::OtherBuild(pins) => Some(pins),
    };
    let addresses = found.into_iter().map(|(name, rva)| {
        let pin = pinned.map_or(Pin::NotPinned, |pins| pin(pins, &format!("{feature}.{name}"), rva));
        Address { name, rva, pin }
    });
    Outcome::Found(addresses.collect())
}

fn image_relative(text: &str, base: usize, size: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("0x") {
        out.push_str(&rest[..at]);
        let digits = rest[at + 2..]
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(rest.len() - at - 2);
        let token = &rest[at..at + 2 + digits];
        match usize::from_str_radix(&token[2..], 16)
            .ok()
            .and_then(|value| pins::Address::of(base, size, value))
        {
            Some(pins::Address(rva)) => {
                let _ = write!(out, "image+{rva:#x}");
            }
            None => out.push_str(token),
        }
        rest = &rest[at + 2 + digits..];
    }
    out.push_str(rest);
    out
}

fn relative_text(outcome: Outcome, image: &Image) -> Outcome {
    let relative = |text: String| image_relative(&text, image.base, image.size);
    match outcome {
        Outcome::Refused(text) => Outcome::Refused(relative(text)),
        Outcome::Panicked(text) => Outcome::Panicked(relative(text)),
        other @ (Outcome::Found(_)
        | Outcome::StillRefused(_)
        | Outcome::TimedOut
        | Outcome::NotRun(_)
        | Outcome::NotBuilt(_)) => other,
    }
}

fn relative_answer(answer: Answer, image: &Image) -> Answer {
    answer.map_err(|outcome| relative_text(outcome, image))
}

fn rva(image: &Image, name: &str, at: usize) -> Result<usize, String> {
    pins::Address::of(image.base, image.size, at)
        .map(|pins::Address(rva)| rva)
        .ok_or_else(|| format!("{name} lies outside the image."))
}

fn rvas(image: &Image, found: Located) -> Located {
    found?
        .into_iter()
        .map(|Found { name, at }| {
            let at = at.map(|at| rva(image, name, at)).transpose()?;
            Ok(Found { name, at })
        })
        .collect()
}

type DeclaredSites = Vec<Vec<(usize, Result<usize, String>)>>;

struct DeclaredFeature<'a> {
    plugin: &'a str,
    sites: Vec<(String, Result<usize, String>)>,
}

fn declared_name(builtin: &Builtin, index: usize) -> (String, String) {
    let find = &builtin.patches[index]["find"];
    match declared::PINNED.iter().find(|(text, _)| find == text) {
        Some((_, scope)) => ((*scope).to_owned(), "site".to_owned()),
        None => (
            format!("declared.{}", snake_case(&builtin.name)),
            format!("patch.{index}"),
        ),
    }
}

fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous: Option<char> = None;
    for character in name.chars() {
        if character.is_ascii_uppercase()
            && previous.is_some_and(|previous| previous.is_ascii_lowercase() || previous.is_ascii_digit())
        {
            out.push('_');
        }
        out.push(match character {
            'A'..='Z' => character.to_ascii_lowercase(),
            'a'..='z' | '0'..='9' => character,
            _ => '_',
        });
        previous = Some(character);
    }
    out
}

fn declared_features(
    builtins: &[Builtin],
    platform: Platform,
    located: Result<DeclaredSites, Outcome>,
    image: &Image,
) -> Vec<(String, String, Answer)> {
    let located = match located {
        Ok(located) => located,
        Err(outcome) => {
            let names: BTreeMap<String, &str> = builtins
                .iter()
                .flat_map(|builtin| {
                    declared::applying(&builtin.patches, platform)
                        .map(move |(index, _)| (declared_name(builtin, index).0, builtin.name.as_str()))
                })
                .collect();
            return names
                .into_iter()
                .map(|(name, plugin)| (name, plugin.to_owned(), Err(outcome.clone())))
                .collect();
        }
    };
    let mut features: BTreeMap<String, DeclaredFeature> = BTreeMap::new();
    for (builtin, located) in builtins.iter().zip(located) {
        for (index, site) in located {
            let (feature, address) = declared_name(builtin, index);
            let site = site.and_then(|at| rva(image, &address, at));
            features
                .entry(feature)
                .or_insert_with(|| DeclaredFeature {
                    plugin: &builtin.name,
                    sites: Vec::new(),
                })
                .sites
                .push((address, site));
        }
    }
    features
        .into_iter()
        .map(|(name, DeclaredFeature { plugin, sites })| {
            let refusals: Vec<String> = sites
                .iter()
                .filter_map(|(address, site)| site.as_ref().err().map(|refusal| format!("{address}: {refusal}")))
                .collect();
            let answer = if refusals.is_empty() {
                Ok(sites.into_iter().map(|(name, site)| (name, site.ok())).collect())
            } else {
                Err(Outcome::Refused(refusals.join(", ")))
            };
            (name, plugin.to_owned(), answer)
        })
        .collect()
}

struct Loaded {
    image: Image,
    _memory: Vec<u64>,
}

fn run_platform(
    platform: Platform,
    loaded: Arc<Loaded>,
    version: Option<String>,
    builtins: &[Builtin],
    plugins: &BTreeMap<&'static str, Affected>,
    workers: NonZeroUsize,
) -> Result<Ran, String> {
    let image = &loaded.image;
    let identity = pins::identity(image).map_err(|error| format!("{}: {error}", platform.variable()))?;
    if identity.platform != platform {
        return Err(format!(
            "{} holds a {} image, not a {} one.",
            platform.variable(),
            identity.platform.name(),
            platform.name()
        ));
    }
    let target = Target {
        platform,
        arch: if image.arm64 { Arch::Arm64 } else { Arch::X64 },
    };
    let reference = identity
        .reference()
        .map_err(|error| format!("The pins for {} cannot be read: {error}", platform.name()))?;
    let index = Arc::clone(&loaded);
    guarded("index", LOCATE_LIMIT, move || index.image.build_tables()).map_err(|stopped| match stopped {
        Stopped::Panicked(message) => format!(
            "The index of the {} image could not be built: {message}",
            platform.name()
        ),
        Stopped::TimedOut => format!(
            "The index of the {} image took longer than {} s to build.",
            platform.name(),
            LOCATE_LIMIT.as_secs()
        ),
    })?;
    let plugins_of = |name: &str| plugins[name].clone();
    let pins = match &reference {
        None => Against::Nothing,
        Some(reference) if reference.build == identity.build => Against::OwnBuild(&reference.snapshot),
        Some(reference) => Against::OtherBuild(&reference.snapshot),
    };
    let deadline = Instant::now() + PLATFORM_BUDGET;
    let located: Vec<&'static Feature> = features::all()
        .filter(|feature| (feature.report.runs_on)(target))
        .collect();
    let answers = side_by_side(workers, &located, |feature| {
        let locate = feature.report.locate;
        let loaded = Arc::clone(&loaded);
        run_before(deadline, feature.name, move || {
            rvas(&loaded.image, locate(&loaded.image, target))
        })
    })
    .map_err(|error| format!("The locator threads for {} did not start: {error}.", platform.name()))?;
    let mut features: Vec<FeatureReport> = located
        .into_iter()
        .zip(answers)
        .map(|(feature, answer)| FeatureReport {
            name: feature.name.to_owned(),
            plugins: plugins_of(feature.name),
            outcome: compare(relative_answer(answer, image), pins, feature.name),
        })
        .collect();
    features.extend(
        features::GATED
            .into_iter()
            .filter(|gated| !(gated.runs_on)(Target::HOST) && (gated.runs_on)(target))
            .map(|gated| FeatureReport {
                name: gated.name.to_owned(),
                plugins: plugins_of(gated.name),
                outcome: Outcome::NotBuilt(gated.not_built.to_owned()),
            }),
    );
    let in_order: Vec<(String, Vec<Value>)> = builtins
        .iter()
        .map(|builtin| (builtin.name.clone(), builtin.patches.clone()))
        .collect();
    let declared_image = Arc::clone(&loaded);
    let located = match time_left(deadline) {
        Some(limit) => guarded("declared", limit.duration(), move || {
            let plugins: Vec<(&str, &[Value])> = in_order
                .iter()
                .map(|(name, patches)| (name.as_str(), patches.as_slice()))
                .collect();
            declared::locate_in_order(&declared_image.image, platform, &plugins)
        })
        .map_err(|cut| stopped(cut, limit)),
        None => Err(Outcome::NotRun(BUDGET_SPENT.to_owned())),
    };
    features.extend(
        declared_features(builtins, platform, located, image)
            .into_iter()
            .map(|(name, plugin, answer)| FeatureReport {
                outcome: compare(relative_answer(answer, image), pins, &name),
                plugins: Affected::Only(BTreeSet::from([plugin])),
                name,
            }),
    );
    features.sort_by(|one, other| one.name.cmp(&other.name));
    Ok(Ran {
        version,
        build: identity.build,
        arch: target.arch,
        pins: reference.map(|reference| reference.build),
        features,
    })
}

fn version(path: &Path) -> Option<String> {
    path.ancestors()
        .find(|folder| folder.file_name().is_some_and(|name| name == "files"))
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

fn load(platform: Platform) -> Result<(Arc<Loaded>, Option<String>), String> {
    let variable = platform.variable();
    let path = std::env::var_os(variable).ok_or_else(|| format!("{variable} is not set."))?;
    let loaded = catch_unwind(|| crate::utils::image::testing::load(variable))
        .map_err(|panic| format!("{variable} cannot be read: {}", panic_message(panic.as_ref())))?;
    let (memory, image) = loaded.ok_or_else(|| format!("{variable} is not set."))?;
    let loaded = Loaded { image, _memory: memory };
    Ok((Arc::new(loaded), version(Path::new(&path))))
}

fn write(folder: &Path, report: &Report) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|error| format!("The report folder cannot be made: {error}."))?;
    for (file, text) in [
        (JSON_FILE, render::json(report)),
        (MARKDOWN_FILE, render::markdown(report)),
    ] {
        crate::utils::files::replace(&folder.join(file), &text)
            .map_err(|error| format!("{file} cannot be written: {error}."))?;
    }
    Ok(())
}

fn workers_each(platforms: usize) -> NonZeroUsize {
    let cores = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    NonZeroUsize::new(cores / platforms.max(1)).unwrap_or(NonZeroUsize::MIN)
}

fn run(folder: &Path) -> (Report, Vec<String>) {
    let mut report = Report {
        host: Target::HOST,
        platforms: PLATFORMS
            .into_iter()
            .map(|platform| match std::env::var_os(platform.variable()) {
                Some(_) => (platform, Progress::Pending),
                None => (platform, Progress::NotRun),
            })
            .collect(),
    };
    let mut unwritten: Vec<String> = write(folder, &report).err().into_iter().collect();
    let prepared = builtins().map(|builtins| {
        let plugins = plugins_by_feature(&builtins);
        (builtins, plugins)
    });
    let pending: Vec<(usize, Platform)> = report
        .platforms
        .iter()
        .enumerate()
        .filter(|(_, (_, progress))| *progress != Progress::NotRun)
        .map(|(index, (platform, _))| (index, *platform))
        .collect();
    let workers = workers_each(pending.len());
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        let mut runs = Vec::new();
        for (index, platform) in pending {
            let (finished, prepared) = (sender.clone(), &prepared);
            let spawned = std::thread::Builder::new()
                .name(format!("report {}", platform.name()))
                .spawn_scoped(scope, move || {
                    let started = Instant::now();
                    let ran = prepared
                        .as_ref()
                        .map_err(String::clone)
                        .and_then(|(builtins, plugins)| {
                            let (loaded, version) = load(platform)?;
                            run_platform(platform, loaded, version, builtins, plugins, workers)
                        });
                    let _ = finished.send((index, ran, started.elapsed()));
                });
            match spawned {
                Ok(run) => runs.push(run),
                Err(error) => {
                    let refused = Err(format!("The thread for {} did not start: {error}.", platform.name()));
                    let _ = sender.send((index, refused, Duration::ZERO));
                }
            }
        }
        drop(sender);
        for (index, ran, took) in receiver {
            report.platforms[index].1 = match ran {
                Ok(ran) => Progress::Ran(ran),
                Err(error) => Progress::Failed(error),
            };
            println!("{}: {:.1} s", report.platforms[index].0.name(), took.as_secs_f64());
            unwritten.extend(write(folder, &report).err());
        }
        for run in runs {
            if let Err(panic) = run.join() {
                std::panic::resume_unwind(panic);
            }
        }
    });
    (report, unwritten)
}

#[test]
fn locator_report() {
    let Some(folder) = std::env::var_os(OUTPUT) else {
        println!("{OUTPUT} is not set, skipping");
        return;
    };
    let (report, unwritten) = run(Path::new(&folder));
    println!("{}", render::summary(&report));
    let failed: Vec<String> = unwritten
        .into_iter()
        .chain(
            report
                .failed()
                .map(|(platform, error)| format!("{}: {error}", platform.name())),
        )
        .collect();
    assert!(
        failed.is_empty(),
        "The report did not run in full. {}",
        failed.join(" ")
    );
    let changed = report.changed();
    let strict = std::env::var_os(STRICT).is_some_and(|strict| strict == "1");
    assert!(
        !strict || changed == 0,
        "{changed} features changed against the pins and {STRICT} is set, so the run fails."
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::NonZeroUsize;
    use std::time::{Duration, Instant};

    use super::{
        Affected, Against, Answer, FeatureReport, Limit, Outcome, Pin, Progress, Ran, Report, compare, run_one, rvas,
        taken_from_equicord, uses, version,
    };
    use crate::features::{Arch, Found, Missed, Platform, Target};
    use crate::utils::image::Image;
    use crate::utils::pins::Snapshot;

    const SHORT: Limit = Limit::Own(Duration::from_secs(10));

    #[test]
    fn a_locator_that_finds_reports_its_addresses() {
        let answer = run_one("finds", SHORT, || Ok(vec![Found::new("entry", 0x10)]));
        assert_eq!(answer, Ok(vec![("entry".to_owned(), Some(0x10))]));
    }

    #[test]
    fn a_locator_that_refuses_reports_its_own_text() {
        let answer = run_one("refuses", SHORT, || {
            Err(Missed::Refused("entry not unique (2 matches)".to_owned()))
        });
        assert_eq!(answer, Err(Outcome::Refused("entry not unique (2 matches)".to_owned())));
    }

    #[test]
    fn a_locator_that_panics_reports_the_message_and_the_run_goes_on() {
        let answer = run_one("panics", SHORT, || panic!("index out of bounds"));
        assert_eq!(answer, Err(Outcome::Panicked("index out of bounds".to_owned())));
        let next = run_one("after", SHORT, || Err(Missed::NotBuilt("Not here.")));
        assert_eq!(next, Err(Outcome::NotBuilt("Not here.".to_owned())));
    }

    #[test]
    fn a_locator_that_runs_too_long_times_out() {
        let answer = run_one("hangs", Limit::Own(Duration::from_millis(50)), || {
            std::thread::sleep(Duration::from_millis(500));
            Ok(Vec::new())
        });
        assert_eq!(answer, Err(Outcome::TimedOut));
    }

    #[test]
    fn a_locator_the_budget_cut_short_timed_out_under_it_and_breaks_no_plugin() {
        let answer = run_one("late", Limit::Budget(Duration::from_millis(50)), || {
            std::thread::sleep(Duration::from_millis(500));
            Ok(Vec::new())
        });
        assert_eq!(answer, Err(Outcome::NotRun(super::BUDGET_CUT.to_owned())));
        let report = ran(vec![FeatureReport {
            name: "late".to_owned(),
            plugins: Affected::Every,
            outcome: compare(answer, Against::Nothing, "late"),
        }]);
        assert!(report.broken_plugins().is_empty());
    }

    #[test]
    fn work_done_side_by_side_comes_back_in_the_order_of_its_items() {
        let items: Vec<u64> = (0..8).collect();
        let doubled = super::side_by_side(NonZeroUsize::new(items.len()).unwrap(), &items, |item| {
            std::thread::sleep(Duration::from_millis((8 - item) * 25));
            item * 2
        })
        .unwrap();
        assert_eq!(doubled, [0, 2, 4, 6, 8, 10, 12, 14]);
    }

    #[test]
    fn a_panic_in_work_done_side_by_side_reaches_the_caller_with_its_message() {
        let items: Vec<u64> = (0..8).collect();
        let panic = std::panic::catch_unwind(|| {
            super::side_by_side(NonZeroUsize::new(2).unwrap(), &items, |&item| {
                assert_ne!(item, 5, "item five");
                item
            })
        })
        .unwrap_err();
        assert!(super::panic_message(panic.as_ref()).contains("item five"));
    }

    #[test]
    fn locators_side_by_side_past_the_budget_are_not_run() {
        let items = ["late", "later"];
        let spent = super::side_by_side(NonZeroUsize::new(2).unwrap(), &items, |name| {
            super::run_before(Instant::now(), name, || Ok(vec![Found::new("entry", 0x10)]))
        })
        .unwrap();
        let not_run = || Err(Outcome::NotRun(super::BUDGET_SPENT.to_owned()));
        assert_eq!(spent, [not_run(), not_run()]);
        let in_time = super::side_by_side(NonZeroUsize::new(2).unwrap(), &items, |name| {
            super::run_before(Instant::now() + Duration::from_secs(60), name, || {
                Ok(vec![Found::new("entry", 0x10)])
            })
        })
        .unwrap();
        let found = || Ok(vec![("entry".to_owned(), Some(0x10))]);
        assert_eq!(in_time, [found(), found()]);
    }

    #[test]
    fn addresses_inside_the_image_read_as_offsets() {
        let text = "no function around 0x7ff612345678, 2 at 0x10 and 0x7ff600000000x";
        assert_eq!(
            super::image_relative(text, 0x7ff600000000, 0x2000_0000),
            "no function around image+0x12345678, 2 at 0x10 and image+0x0x"
        );
        assert_eq!(super::image_relative("ends in 0x", 0, 1), "ends in 0x");
    }

    #[test]
    fn the_version_is_the_folder_above_files() {
        let path = std::path::Path::new("images/win-x64/2.0.1/files/Discord.exe");
        assert_eq!(version(path).as_deref(), Some("2.0.1"));
        assert_eq!(version(std::path::Path::new("elsewhere/Discord.exe")), None);
    }

    #[test]
    fn a_bundle_uses_an_api_path_only_through_what_it_takes() {
        let code = "var { definePlugin, ui, native: n } = equicord;\nui.contextMenus.add(1);\n\"equicord:ping\"";
        let taken = taken_from_equicord(code);
        assert_eq!(taken, BTreeSet::from(["definePlugin", "native", "ui"]));
        assert!(uses(code, &taken, "ui.contextMenus"));
        assert!(!uses(code, &taken, "ui.headerBar"));
        assert!(uses(code, &taken, "native"));
        assert!(!uses(code, &taken, "gateway"));
        assert!(uses(code, &taken, "equicord:ping"));
        assert!(!uses(code, &taken, "equicord:pong"));
        let other = "var { stores } = equicord;\nconst ui = {}; ui.contextMenus;";
        assert!(!uses(other, &taken_from_equicord(other), "ui.contextMenus"));
    }

    #[test]
    fn a_bundle_uses_an_api_path_it_reads_from_equicord_directly() {
        let c = "await equicord.RestAPI.get({})";
        assert!(uses(c, &taken_from_equicord(c), "RestAPI"));
        let ui = "equicord.ui.headerBar.add(1)";
        assert!(uses(ui, &taken_from_equicord(ui), "ui.headerBar"));
        assert!(!uses(ui, &taken_from_equicord(ui), "ui.contextMenus"));
        let longer = "equicord.RestAPIs.get(); notequicord.RestAPI.get(); x.equicord.RestAPI.get()";
        assert!(!uses(longer, &taken_from_equicord(longer), "RestAPI"));
    }

    fn ran(features: Vec<FeatureReport>) -> Report {
        Report {
            host: Target::HOST,
            platforms: vec![(
                Platform::Linux,
                Progress::Ran(Ran {
                    version: None,
                    build: "1".to_owned(),
                    arch: Arch::X64,
                    pins: None,
                    features,
                }),
            )],
        }
    }

    #[test]
    fn a_feature_the_budget_left_unrun_breaks_no_plugin_but_counts_as_a_change() {
        let report = ran(vec![FeatureReport {
            name: "late".to_owned(),
            plugins: Affected::Every,
            outcome: Outcome::NotRun(super::BUDGET_SPENT.to_owned()),
        }]);
        assert!(report.broken_plugins().is_empty());
        assert_eq!(report.counts().not_run, 1);
        assert_eq!(report.changed(), 1);
    }

    #[test]
    fn a_refusal_the_pins_record_as_nothing_found_is_still_refused() {
        let none = Snapshot::parse("krisp.init = none\nkrisp.other = none\n").unwrap();
        let found = Snapshot::parse("krisp.init = 0x10\nkrisp.other = none\n").unwrap();
        let refused = || Outcome::Refused("init not unique (0 matches)".to_owned());
        let judge = |feature: &str, pins| compare(Err(refused()), pins, feature);
        assert_eq!(
            judge("krisp", Against::OtherBuild(&none)),
            Outcome::StillRefused("init not unique (0 matches)".to_owned())
        );
        assert_eq!(judge("krisp", Against::OtherBuild(&found)), refused());
        assert_eq!(judge("other", Against::OtherBuild(&none)), refused());
        assert_eq!(judge("krisp", Against::Nothing), refused());
        let report = ran(vec![FeatureReport {
            name: "krisp".to_owned(),
            plugins: Affected::Every,
            outcome: judge("krisp", Against::OtherBuild(&none)),
        }]);
        assert_eq!(report.changed(), 0);
        assert_eq!(report.broken_plugins().len(), 1);
    }

    #[test]
    fn a_pin_that_does_not_parse_is_named_and_differs() {
        let pins = Snapshot::parse("hook.entry = 5\nhook.tail = 0x20\n").unwrap();
        let found: Answer = Ok(vec![("entry".to_owned(), Some(0x10)), ("tail".to_owned(), Some(0x20))]);
        let Outcome::Found(addresses) = compare(found, Against::OtherBuild(&pins), "hook") else {
            panic!("a found outcome stays found");
        };
        let pins: Vec<Pin> = addresses.into_iter().map(|address| address.pin).collect();
        assert_eq!(pins, [Pin::Unparsable("5".to_owned()), Pin::Same]);
    }

    fn found(names: &[(&str, Option<usize>)]) -> Answer {
        Ok(names.iter().map(|(name, rva)| ((*name).to_owned(), *rva)).collect())
    }

    #[test]
    fn a_returned_name_the_feature_pins_lack_is_missing_and_a_helper_pin_is_not_judged() {
        let pins = Snapshot::parse("user_area.last_child = 0x10\nuser_area.render = 0x20\n").unwrap();
        let outcome = compare(
            found(&[("controls", Some(0x30))]),
            Against::OtherBuild(&pins),
            "user_area",
        );
        assert!(outcome.status().changed());
        let Outcome::Found(addresses) = outcome else {
            panic!("a found outcome stays found");
        };
        let judged: Vec<(&str, Option<usize>, &Pin)> = addresses
            .iter()
            .map(|address| (address.name.as_str(), address.rva, &address.pin))
            .collect();
        assert_eq!(judged, [("controls", Some(0x30), &Pin::Missing)]);
    }

    #[test]
    fn a_scope_with_no_pins_is_not_pinned_and_the_same_names_are_as_before() {
        let pins = Snapshot::parse("hook.entry = 0x10\nhook.tail = none\n").unwrap();
        let same = compare(
            found(&[("entry", Some(0x10)), ("tail", None)]),
            Against::OtherBuild(&pins),
            "hook",
        );
        assert!(!same.status().changed());
        let fresh = compare(found(&[("entry", Some(0x10))]), Against::OtherBuild(&pins), "other");
        assert!(!fresh.status().changed());
        let Outcome::Found(addresses) = fresh else {
            panic!("a found outcome stays found");
        };
        assert_eq!(addresses[0].pin, Pin::NotPinned);
    }

    #[test]
    fn names_a_locator_test_pins_under_the_feature_itself_are_not_judged() {
        let pins = Snapshot::parse("declared.gate_skip.site = 0x10\ndeclared.gate_skip.original.0 = 0x74\n").unwrap();
        let outcome = compare(
            found(&[("site", Some(0x10))]),
            Against::OtherBuild(&pins),
            "declared.gate_skip",
        );
        assert!(!outcome.status().changed(), "{outcome:?}");
    }

    #[test]
    fn an_address_is_judged_against_the_feature_pins_the_locator_test_writes() {
        let pins = Snapshot::parse("user_area.last_child = 0x10\n").unwrap();
        assert!(
            compare(found(&[("last_child", None)]), Against::OtherBuild(&pins), "user_area")
                .status()
                .changed()
        );
    }

    #[test]
    fn a_declared_patch_name_is_a_valid_pin_name() {
        let builtin = crate::bridge::Builtin {
            name: "SomePlugin".to_owned(),
            code: "",
            patches: vec![serde_json::json!({ "find": "nothing pins this" })],
        };
        let (feature, address) = super::declared_name(&builtin, 0);
        assert_eq!(feature, "declared.some_plugin");
        assert!(Snapshot::parse(&format!("{feature}.{address} = 0x1\n")).is_ok());
    }

    #[test]
    fn a_feature_without_lines_in_its_own_build_pins_is_missing_every_name() {
        let pins = Snapshot::parse("other.entry = 0x10\n").unwrap();
        let judge = |against| compare(found(&[("entry", Some(0x10))]), against, "hook");
        let Outcome::Found(addresses) = judge(Against::OwnBuild(&pins)) else {
            panic!("a found outcome stays found");
        };
        assert_eq!(addresses[0].pin, Pin::Missing);
        assert!(judge(Against::OwnBuild(&pins)).status().changed());
        assert!(!judge(Against::OtherBuild(&pins)).status().changed());
        assert!(!judge(Against::Nothing).status().changed());
    }

    #[test]
    fn an_address_outside_the_image_is_refused() {
        let image = Image::new(0x1000, 0x100);
        assert_eq!(
            rvas(
                &image,
                Ok(vec![Found::new("entry", 0x1010), Found::maybe("tail", None)])
            ),
            Ok(vec![Found::new("entry", 0x10), Found::maybe("tail", None)])
        );
        assert_eq!(
            rvas(&image, Ok(vec![Found::new("entry", 0x1100)])),
            Err(Missed::Refused("entry lies outside the image.".to_owned()))
        );
        assert_eq!(
            rvas(&image, Ok(vec![Found::new("entry", 0x10)])),
            Err(Missed::Refused("entry lies outside the image.".to_owned()))
        );
    }

    #[test]
    fn every_plugin_a_feature_names_or_uses_exists() {
        use crate::bridge::{Builtin, builtins};
        use crate::features::{GATED, Plugins, all};
        let builtins: Vec<Builtin> = builtins().unwrap_or_else(|error| panic!("{error}"));
        let known: BTreeSet<&str> = builtins
            .iter()
            .map(|builtin| builtin.name.as_str())
            .chain(crate::plugins::NATIVE.iter().map(|plugin| plugin.name))
            .collect();
        let plugins = all().map(|feature| (feature.name, feature.report.plugins, true)).chain(
            GATED
                .into_iter()
                .filter(|gated| !(gated.runs_on)(Target::HOST))
                .map(|gated| (gated.name, gated.plugins, false)),
        );
        for (feature, plugins, built_here) in plugins {
            match plugins {
                Plugins::Core => {}
                Plugins::Named(names) if built_here => {
                    for name in names {
                        assert!(known.contains(name), "{} names {name}, which is no plugin.", feature);
                    }
                }
                Plugins::Named(_) => {}
                Plugins::Using(needles) => {
                    for needle in needles {
                        assert!(
                            builtins.iter().any(|builtin| uses(
                                builtin.code,
                                &taken_from_equicord(builtin.code),
                                needle
                            )),
                            "{} lists {needle}, which no built-in plugin uses.",
                            feature
                        );
                    }
                }
            }
        }
    }
}
