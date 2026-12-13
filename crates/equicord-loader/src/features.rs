//! The Phoenix features attach installs from one list, in attach order. on_attach installs from this list
//! and the locator report locates from it, so a feature is in both or in neither. Some installs locate
//! outside this list, among them the settings sidebar and its artwork, the GPUI controls, the users API and
//! notrack's own install, and the report does not cover them.

use crate::utils::image::Image;

/// One hooked or patched Phoenix behavior: how attach installs it and, in tests, how the report locates it.
pub struct Feature {
    pub name: &'static str,
    pub attach: Attach,
    #[cfg(test)]
    pub report: Report,
}

pub struct Attach {
    install: Install,
    without_host: WithoutHost,
    when: fn() -> bool,
}

enum Install {
    Line(fn(&Image) -> String),
    Lines(fn(&Image) -> Vec<String>),
}

enum WithoutHost {
    Named,
    Silent,
    Group(&'static str),
}

fn always() -> bool {
    true
}

impl Attach {
    pub const fn line(install: fn(&Image) -> String) -> Attach {
        Attach {
            install: Install::Line(install),
            without_host: WithoutHost::Named,
            when: always,
        }
    }

    pub const fn lines(install: fn(&Image) -> Vec<String>) -> Attach {
        Attach {
            install: Install::Lines(install),
            without_host: WithoutHost::Named,
            when: always,
        }
    }

    /// Says nothing when there is no host image.
    pub const fn silent(self) -> Attach {
        Attach {
            without_host: WithoutHost::Silent,
            ..self
        }
    }

    /// Says `group` instead of the feature's own name when there is no host image.
    pub const fn group(self, group: &'static str) -> Attach {
        Attach {
            without_host: WithoutHost::Group(group),
            ..self
        }
    }

    /// Installs only while `when` holds, like a native plugin that is off.
    pub const fn when(self, when: fn() -> bool) -> Attach {
        Attach { when, ..self }
    }
}

impl Feature {
    /// Installs the feature into `host` and adds its status lines.
    pub fn attach(&self, host: Option<&Image>, status: &mut Vec<String>) {
        if !(self.attach.when)() {
            return;
        }
        let Some(host) = host else {
            match self.attach.without_host {
                WithoutHost::Named => status.push(format!("{}: host image not found", self.name)),
                WithoutHost::Group(group) => status.push(format!("{group}: host image not found")),
                WithoutHost::Silent => {}
            }
            return;
        };
        match self.attach.install {
            Install::Line(install) => status.push(install(host)),
            Install::Lines(install) => status.extend(install(host)),
        }
    }
}

/// Opens the access gate, first of all.
pub const GATE: &Feature = &crate::patches::gate::FEATURE;

/// The features attach installs after the declared patches, in order.
pub const ATTACH: &[&Feature] = &[
    #[cfg(any(windows, all(target_os = "macos", target_arch = "aarch64")))]
    &crate::plugins::devtools::FEATURE,
    &crate::patches::gateway::FEATURE,
    #[cfg(any(windows, target_os = "macos"))]
    &crate::api::rest::FEATURE,
    #[cfg(any(windows, target_os = "macos"))]
    &crate::patches::typing::FEATURE,
    #[cfg(any(windows, target_os = "macos"))]
    &crate::plugin_api::notifications::FEATURE,
    &crate::plugin_api::context_menu::FEATURE,
    &crate::plugin_api::commands::picker::FEATURE,
    &crate::plugin_api::badges::row::FEATURE,
    &crate::plugin_api::notices::banner::FEATURE,
    &crate::plugin_api::chat_buttons::FEATURE,
    &crate::components::expression_picker::FEATURE,
    &crate::plugin_api::header_bar::FEATURE,
    &crate::plugin_api::header_bar::title_bar::FEATURE,
    #[cfg(all(windows, target_arch = "x86_64"))]
    &crate::patches::middle_click_tweaks::TOOLBOX_INPUT,
    &crate::plugin_api::user_area::FEATURE,
    &crate::plugin_api::message_popover::FEATURE,
    &crate::plugin_api::profile_sections::FEATURE,
    &crate::plugin_api::server_list::FEATURE,
    &crate::plugin_api::member_list_decorators::header::FEATURE,
    &crate::plugin_api::message_decorations::FEATURE,
    &crate::components::theme_engine::FEATURE,
    #[cfg(windows)]
    &crate::patches::text_gamma::FEATURE,
    &crate::patches::disable_call_idle::FEATURE,
    &crate::patches::unlimited_accounts::FEATURE,
    &crate::patches::bypass_pin_prompt::FEATURE,
    &crate::patches::limitless_screenshare::FEATURE,
    &crate::patches::streaming_codec_disabler::FEATURE,
    &crate::patches::no_rpc::FEATURE,
    &crate::patches::volume_booster::FEATURE,
    &crate::patches::block_krisp::FEATURE,
    &crate::patches::unlocked_avatar_zoom::FEATURE,
    &crate::patches::no_mosaic::FEATURE,
    &crate::patches::never_pause_previews::FEATURE,
    &crate::patches::better_upload_button::FEATURE,
    &crate::patches::no_typing_animation::FEATURE,
    &crate::patches::gif_paste::FEATURE,
    &crate::patches::better_folders::FEATURE,
    &crate::patches::middle_click_tweaks::FEATURE,
    &crate::patches::blur_nsfw::FEATURE,
    &crate::patches::better_gif_picker::FEATURE,
    &crate::patches::cleaner_channel_groups::FEATURE,
    &crate::patches::plain_folder_icon::FEATURE,
    &crate::patches::color_sighted::FEATURE,
    &crate::patches::no_role_headers::FEATURE,
    &crate::patches::better_activities::FEATURE,
    &crate::patches::force_owner_crown::FEATURE,
    &crate::patches::clickable_roles::FEATURE,
    &crate::plugin_api::member_list_decorators::rows::FEATURE,
    &crate::patches::alt_krisp_switch::FEATURE,
    &crate::patches::advanced_permissions::FEATURE,
    &crate::patches::always_expand_profiles::FEATURE,
    &crate::patches::always_expand_roles::FEATURE,
    &crate::patches::always_trust::FEATURE,
    &crate::patches::mic_loopback_tester::FEATURE,
    &crate::patches::font_loader::FEATURE,
    &crate::patches::native_audio::FEATURE,
    &crate::patches::message_alerts::FEATURE,
    &crate::patches::open_channel::FEATURE,
    &crate::patches::anonymise_file_names::FEATURE,
    &crate::patches::auto_zipper::FEATURE,
    #[cfg(any(windows, target_os = "macos"))]
    &crate::patches::messages::FEATURE,
    &crate::plugins::notrack::events::FEATURE,
];

/// Turns off the build expiry, last, after the settings sidebar.
pub const BUILD_EXPIRY: &Feature = &crate::plugins::build_expiry::FEATURE;

/// Every feature, gate first and build expiry last.
#[cfg(test)]
pub fn all() -> impl Iterator<Item = &'static Feature> {
    std::iter::once(GATE)
        .chain(ATTACH.iter().copied())
        .chain(std::iter::once(BUILD_EXPIRY))
}

/// The operating system a Phoenix image was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Platform {
    Windows,
    Linux,
    Macos,
}

impl Platform {
    /// The name declared patches and pin files use for the platform.
    pub fn name(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Macos => "macos",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
}

/// The platform and architecture a Phoenix image was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub platform: Platform,
    pub arch: Arch,
}

impl Target {
    /// The target this loader was built for, so the image it attaches to.
    pub const HOST: Target = Target {
        platform: if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Macos
        } else {
            Platform::Linux
        },
        arch: if cfg!(target_arch = "aarch64") {
            Arch::Arm64
        } else {
            Arch::X64
        },
    };
}

/// Windows on x64, the one target some features install on.
pub fn windows_x64(target: Target) -> bool {
    target.platform == Platform::Windows && target.arch == Arch::X64
}

/// Which plugins go dark when a feature cannot be located.
#[derive(Clone, Copy)]
#[cfg(test)]
pub enum Plugins {
    /// Equicord itself, so every plugin.
    Core,
    /// These plugins, by name.
    Named(&'static [&'static str]),
    /// Every built-in plugin that uses one of these API paths. A bundle uses `ui.contextMenus` when it reads
    /// `equicord.ui.contextMenus`, or takes `ui` from the `equicord` global and has the path. It uses
    /// `gateway` when it reads `equicord.gateway` or takes the name. A name with a colon is an event the
    /// bundle listens for by its quoted name.
    Using(&'static [&'static str]),
}

/// A located address, named as the locator tests pin it under the feature's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
pub struct Found {
    pub name: &'static str,
    pub at: Option<usize>,
}

#[cfg(test)]
impl Found {
    pub fn new(name: &'static str, at: usize) -> Found {
        Found { name, at: Some(at) }
    }

    pub fn maybe(name: &'static str, at: Option<usize>) -> Found {
        Found { name, at }
    }
}

/// Why a feature has nothing located.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(test)]
pub enum Missed {
    /// The locator refused, with its own text.
    Refused(String),
    /// The locator for this image is not built on this host, and why.
    NotBuilt(&'static str),
}

#[cfg(test)]
impl From<String> for Missed {
    fn from(refusal: String) -> Missed {
        Missed::Refused(refusal)
    }
}

#[cfg(test)]
impl From<&str> for Missed {
    fn from(refusal: &str) -> Missed {
        Missed::Refused(refusal.to_owned())
    }
}

#[cfg(test)]
pub type Located = Result<Vec<Found>, Missed>;

#[cfg(test)]
pub struct Report {
    pub runs_on: fn(Target) -> bool,
    pub plugins: Plugins,
    pub locate: fn(&Image, Target) -> Located,
}

#[cfg(test)]
fn everywhere(_: Target) -> bool {
    true
}

#[cfg(test)]
impl Report {
    pub const fn new(plugins: Plugins, locate: fn(&Image, Target) -> Located) -> Report {
        Report {
            runs_on: everywhere,
            plugins,
            locate,
        }
    }

    /// Attach installs the feature only on the targets `runs_on` takes.
    pub const fn on(self, runs_on: fn(Target) -> bool) -> Report {
        Report { runs_on, ..self }
    }
}

/// A feature the attach list builds only on the hosts `runs_on` takes. Where it is not built the report
/// still names it.
#[cfg(test)]
pub struct Gated {
    pub name: &'static str,
    pub not_built: &'static str,
    pub plugins: Plugins,
    pub runs_on: fn(Target) -> bool,
}

#[cfg(test)]
const NOT_ON_WINDOWS_OR_MACOS: &str = "It is built only on Windows and macOS hosts.";
#[cfg(test)]
const NOT_ON_WINDOWS_X64: &str = "It is built only on Windows x64 hosts.";

#[cfg(test)]
fn not_linux(target: Target) -> bool {
    match target.platform {
        Platform::Linux => false,
        Platform::Windows | Platform::Macos => true,
    }
}

#[cfg(test)]
pub const REST: Gated = Gated {
    name: "rest",
    not_built: NOT_ON_WINDOWS_OR_MACOS,
    plugins: Plugins::Using(&["RestAPI"]),
    runs_on: not_linux,
};

#[cfg(test)]
pub const TYPING: Gated = Gated {
    name: "typing",
    not_built: NOT_ON_WINDOWS_OR_MACOS,
    plugins: Plugins::Using(&["native.setSilentTyping"]),
    runs_on: not_linux,
};

#[cfg(test)]
pub const NOTIFICATIONS: Gated = Gated {
    name: "notifications",
    not_built: NOT_ON_WINDOWS_OR_MACOS,
    plugins: Plugins::Using(&["notifications", "native.showToast"]),
    runs_on: not_linux,
};

#[cfg(test)]
pub const MESSAGES: Gated = Gated {
    name: "messages",
    not_built: NOT_ON_WINDOWS_OR_MACOS,
    plugins: Plugins::Using(&["messages"]),
    runs_on: not_linux,
};

#[cfg(test)]
pub const DEVTOOLS: Gated = Gated {
    name: "devtools",
    not_built: "It is built only on Windows and arm64 macOS hosts.",
    plugins: Plugins::Named(&["DevTools"]),
    runs_on: |target| match target.platform {
        Platform::Windows => true,
        Platform::Macos => target.arch == Arch::Arm64,
        Platform::Linux => false,
    },
};

#[cfg(test)]
pub const TOOLBOX_INPUT: Gated = Gated {
    name: "toolbox_input",
    not_built: NOT_ON_WINDOWS_X64,
    plugins: Plugins::Named(&["EquicordToolbox"]),
    runs_on: windows_x64,
};

#[cfg(test)]
pub const TEXT_GAMMA: Gated = Gated {
    name: "text_gamma",
    not_built: "It is built only on Windows hosts.",
    plugins: Plugins::Core,
    runs_on: |target| target.platform == Platform::Windows,
};

/// Every feature the attach list builds only on some hosts. The cfg on its list entry and `runs_on` agree on the host.
#[cfg(test)]
pub const GATED: [&Gated; 7] = [
    &REST,
    &TYPING,
    &NOTIFICATIONS,
    &MESSAGES,
    &DEVTOOLS,
    &TOOLBOX_INPUT,
    &TEXT_GAMMA,
];

#[cfg(test)]
mod tests {
    use super::{Arch, GATED, Platform, Target, all};

    #[test]
    fn a_gated_feature_is_in_the_list_exactly_where_it_runs() {
        for gated in GATED {
            assert_eq!(
                all().any(|feature| feature.name == gated.name),
                (gated.runs_on)(Target::HOST),
                "{} is in the attach list on this host, but its runs_on says otherwise.",
                gated.name
            );
        }
    }

    #[test]
    fn a_gated_feature_reports_on_the_targets_of_its_row() {
        for feature in all() {
            let Some(gated) = GATED.into_iter().find(|gated| gated.name == feature.name) else {
                continue;
            };
            for platform in [Platform::Windows, Platform::Linux, Platform::Macos] {
                for arch in [Arch::X64, Arch::Arm64] {
                    let target = Target { platform, arch };
                    assert_eq!(
                        (feature.report.runs_on)(target),
                        (gated.runs_on)(target),
                        "{} reports on {target:?}, but its GATED row says otherwise.",
                        feature.name
                    );
                }
            }
        }
    }

    #[test]
    fn feature_names_are_unique() {
        let mut names: Vec<&str> = all().map(|feature| feature.name).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "two features share a name");
    }
}
