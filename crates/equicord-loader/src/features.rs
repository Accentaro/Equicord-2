//! The Phoenix features attach installs from one list, in attach order. Some installs locate outside this
//! list, among them the settings sidebar and its artwork, the GPUI controls, the users API and notrack's own
//! install.

use crate::utils::image::Image;

/// One hooked or patched Phoenix behavior and how attach installs it.
pub struct Feature {
    pub name: &'static str,
    pub attach: Attach,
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

#[cfg(test)]
mod tests {
    use super::all;

    #[test]
    fn feature_names_are_unique() {
        let mut names: Vec<&str> = all().map(|feature| feature.name).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "Two features share a name.");
    }
}
