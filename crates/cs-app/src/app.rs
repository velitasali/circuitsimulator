use crate::macos_host;
use crate::path_util::strip_file_url;
use cs_engine::settings;
use cs_engine::star_prompt::{self, StarPromptStatus};
use cs_engine::theme::{ColorId, ColorTheme};
use cs_engine::updater::GITHUB_REPO_URL;
use qtbridge::qobject;

pub struct App {
    window_title: String,
    native_menus: bool,
    custom_titlebar: bool,
    dark_titlebar: bool,
    dark_theme: bool,
    version: String,
    compiled: String,
    qt_version: String,
    about_visible: bool,
    osc_visible: bool,
    la_visible: bool,
    mcu_visible: bool,
    serial_mon_visible: bool,
    terminal_visible: bool,
    settings_visible: bool,
    circuit_settings_visible: bool,
    installer_visible: bool,
    font_family: String,
    font_mono_family: String,
    font_size: i32,
    i18n_tick: i32,
    min_window_width: i32,
    min_window_height: i32,
    default_window_width: i32,
    default_window_height: i32,
    star_prompt_visible: bool,
    star_prompt_recorded: bool,
}

impl Default for App {
    fn default() -> Self {
        let s = cs_engine::settings::get();
        cs_engine::i18n::set_locale(&s.language);
        let dark = macos_host::current_theme_dark();
        Self {
            window_title: "Circuit Simulator".to_string(),
            native_menus: cfg!(target_os = "macos"),
            custom_titlebar: true,
            dark_titlebar: dark,
            dark_theme: dark,
            version: format!("{} at Rev {}", env!("CARGO_PKG_VERSION"), env!("CS_REVNO")),
            compiled: format!("{} (dd-MM-yy)", env!("CS_BUILDDATE")),
            qt_version: crate::native_canvas::qt_version(),
            about_visible: std::env::args().any(|a| a == "--about"),
            osc_visible: false,
            la_visible: false,
            mcu_visible: false,
            serial_mon_visible: false,
            terminal_visible: false,
            settings_visible: false,
            circuit_settings_visible: false,
            installer_visible: false,
            font_family: s.font_name.clone(),
            font_mono_family: s.editor_font_family.clone(),
            font_size: 13,
            i18n_tick: 0,
            min_window_width: cs_engine::settings::MIN_WINDOW_WIDTH,
            min_window_height: cs_engine::settings::MIN_WINDOW_HEIGHT,
            default_window_width: cs_engine::settings::DEFAULT_WINDOW_WIDTH,
            default_window_height: cs_engine::settings::DEFAULT_WINDOW_HEIGHT,
            star_prompt_visible: false,
            star_prompt_recorded: false,
        }
    }
}

#[qobject(Singleton, ConvertToCamelCase)]
impl App {
    qproperty!(
        "windowTitle",
        Read = window_title,
        Write = set_window_title,
        Notify = window_title_changed
    );
    qproperty!("nativeMenus", Read = native_menus, Constant);
    qproperty!("customTitlebar", Read = custom_titlebar, Constant);
    qproperty!(
        "darkTitlebar",
        Read = dark_titlebar,
        Write = set_dark_titlebar,
        Notify = dark_titlebar_changed
    );
    qproperty!("darkTheme", Read = dark_theme, Notify = theme_changed);
    qproperty!(
        "closeHoverBg",
        Read = close_hover_bg,
        Notify = theme_changed
    );
    qproperty!(
        "closeHoverText",
        Read = close_hover_text,
        Notify = theme_changed
    );
    qproperty!("windowShadow", Read = window_shadow, Notify = theme_changed);
    qproperty!(
        "windowShadowInactive",
        Read = window_shadow_inactive,
        Notify = theme_changed
    );
    qproperty!("version", Read = version, Constant);
    qproperty!("compiled", Read = compiled, Constant);
    qproperty!("qtVersion", Read = qt_version, Constant);
    qproperty!(
        "aboutVisible",
        Read = about_visible,
        Write = set_about_visible,
        Notify = about_visible_changed
    );
    qproperty!(
        "oscVisible",
        Read = osc_visible,
        Write = set_osc_visible,
        Notify = osc_visible_changed
    );
    qproperty!(
        "laVisible",
        Read = la_visible,
        Write = set_la_visible,
        Notify = la_visible_changed
    );
    qproperty!(
        "mcuVisible",
        Read = mcu_visible,
        Write = set_mcu_visible,
        Notify = mcu_visible_changed
    );
    qproperty!(
        "serialMonVisible",
        Read = serial_mon_visible,
        Write = set_serial_mon_visible,
        Notify = serial_mon_visible_changed
    );
    qproperty!(
        "terminalVisible",
        Read = terminal_visible,
        Write = set_terminal_visible,
        Notify = terminal_visible_changed
    );
    qproperty!(
        "settingsVisible",
        Read = settings_visible,
        Write = set_settings_visible,
        Notify = settings_visible_changed
    );
    qproperty!(
        "circuitSettingsVisible",
        Read = circuit_settings_visible,
        Write = set_circuit_settings_visible,
        Notify = circuit_settings_visible_changed
    );
    qproperty!(
        "installerVisible",
        Read = installer_visible,
        Write = set_installer_visible,
        Notify = installer_visible_changed
    );
    qproperty!("i18nTick", Read = i18n_tick, Notify = i18n_tick_changed);
    qproperty!("fontFamily", Read = font_family, Notify = font_changed);
    qproperty!(
        "fontMonoFamily",
        Read = font_mono_family,
        Notify = font_changed
    );
    qproperty!("fontSize", Read = font_size, Notify = font_changed);
    qproperty!("fontNormal", Read = font_normal, Notify = font_changed);
    qproperty!("fontSmall", Read = font_small, Notify = font_changed);
    qproperty!("fontMicro", Read = font_micro, Notify = font_changed);
    qproperty!("fontTiny", Read = font_tiny, Notify = font_changed);
    qproperty!("fontTitle", Read = font_title, Notify = font_changed);
    qproperty!("minWindowWidth", Read = min_window_width, Constant);
    qproperty!("minWindowHeight", Read = min_window_height, Constant);
    qproperty!("defaultWindowWidth", Read = default_window_width, Constant);
    qproperty!(
        "defaultWindowHeight",
        Read = default_window_height,
        Constant
    );
    qproperty!("githubRepoUrl", Read = github_repo_url, Constant);
    qproperty!("starPromptForced", Read = star_prompt_forced, Constant);
    qproperty!(
        "starPromptVisible",
        Read = star_prompt_visible,
        Notify = star_prompt_visible_changed
    );

    #[qsignal]
    fn window_title_changed(&mut self);
    #[qsignal]
    fn dark_titlebar_changed(&mut self);
    #[qsignal]
    fn theme_changed(&mut self);

    #[qsignal]
    fn about_visible_changed(&mut self);
    #[qsignal]
    fn osc_visible_changed(&mut self);
    #[qsignal]
    fn la_visible_changed(&mut self);
    #[qsignal]
    fn mcu_visible_changed(&mut self);
    #[qsignal]
    fn serial_mon_visible_changed(&mut self);
    #[qsignal]
    fn terminal_visible_changed(&mut self);
    #[qsignal]
    fn settings_visible_changed(&mut self);
    #[qsignal]
    fn circuit_settings_visible_changed(&mut self);
    #[qsignal]
    fn installer_visible_changed(&mut self);
    #[qsignal]
    fn request_show_about(&mut self);
    #[qsignal]
    fn request_show_osc(&mut self);
    #[qsignal]
    fn request_show_la(&mut self);
    #[qsignal]
    fn request_show_mcu(&mut self);
    #[qsignal]
    fn request_show_serial_mon(&mut self);
    #[qsignal]
    fn request_show_terminal(&mut self);
    #[qsignal]
    fn request_show_settings(&mut self);
    #[qsignal]
    fn request_show_circuit_settings(&mut self);
    #[qsignal]
    fn request_show_installer(&mut self);
    #[qsignal]
    fn i18n_tick_changed(&mut self);
    #[qsignal]
    fn font_changed(&mut self);
    #[qsignal]
    fn focus_search_requested(&mut self);
    #[qsignal]
    fn flush_session(&mut self);
    #[qsignal]
    fn star_prompt_visible_changed(&mut self);

    fn window_title(&self) -> String {
        self.window_title.clone()
    }

    fn native_menus(&self) -> bool {
        self.native_menus
    }

    fn custom_titlebar(&self) -> bool {
        self.custom_titlebar
    }

    fn dark_titlebar(&self) -> bool {
        self.dark_titlebar
    }

    fn dark_theme(&self) -> bool {
        self.dark_theme
    }

    fn close_hover_bg(&self) -> String {
        ColorTheme::get_hex(ColorId::TitlebarCloseHoverBg, self.dark_theme)
    }

    fn close_hover_text(&self) -> String {
        ColorTheme::get_hex(ColorId::TitlebarCloseHoverText, self.dark_theme)
    }

    fn window_shadow(&self) -> String {
        ColorTheme::get_hex(ColorId::WindowShadow, self.dark_theme)
    }

    fn window_shadow_inactive(&self) -> String {
        ColorTheme::get_hex(ColorId::WindowShadowInactive, self.dark_theme)
    }

    fn version(&self) -> String {
        self.version.clone()
    }

    fn compiled(&self) -> String {
        self.compiled.clone()
    }

    fn qt_version(&self) -> String {
        self.qt_version.clone()
    }

    fn about_visible(&self) -> bool {
        self.about_visible
    }

    fn osc_visible(&self) -> bool {
        self.osc_visible
    }

    fn la_visible(&self) -> bool {
        self.la_visible
    }

    fn mcu_visible(&self) -> bool {
        self.mcu_visible
    }

    fn serial_mon_visible(&self) -> bool {
        self.serial_mon_visible
    }

    fn terminal_visible(&self) -> bool {
        self.terminal_visible
    }

    fn settings_visible(&self) -> bool {
        self.settings_visible
    }

    fn circuit_settings_visible(&self) -> bool {
        self.circuit_settings_visible
    }

    fn installer_visible(&self) -> bool {
        self.installer_visible
    }

    fn font_family(&self) -> String {
        self.font_family.clone()
    }

    fn font_mono_family(&self) -> String {
        self.font_mono_family.clone()
    }

    fn font_size(&self) -> i32 {
        self.font_size
    }

    fn font_normal(&self) -> i32 {
        self.font_size
    }

    fn font_small(&self) -> i32 {
        (self.font_size - 1).max(9)
    }

    fn font_micro(&self) -> i32 {
        (self.font_size - 3).max(8)
    }

    fn font_tiny(&self) -> i32 {
        (self.font_size - 4).max(7)
    }

    fn font_title(&self) -> i32 {
        self.font_size + 3
    }

    fn min_window_width(&self) -> i32 {
        self.min_window_width
    }

    fn min_window_height(&self) -> i32 {
        self.min_window_height
    }

    fn default_window_width(&self) -> i32 {
        self.default_window_width
    }

    fn default_window_height(&self) -> i32 {
        self.default_window_height
    }

    fn set_window_title(&mut self, title: String) {
        if self.window_title == title {
            return;
        }
        self.window_title = title;
        self.window_title_changed();
    }

    fn set_dark_titlebar(&mut self, dark: bool) {
        if self.dark_titlebar == dark {
            return;
        }
        self.dark_titlebar = dark;
        macos_host::set_titlebar_dark(dark);
        self.dark_titlebar_changed();
    }

    fn set_about_visible(&mut self, visible: bool) {
        if visible {
            if !self.about_visible {
                self.about_visible = true;
                self.about_visible_changed();
            }
            self.request_show_about();
        } else if self.about_visible {
            self.about_visible = false;
            self.about_visible_changed();
        }
    }

    fn set_osc_visible(&mut self, visible: bool) {
        if visible {
            if !self.osc_visible {
                self.osc_visible = true;
                self.osc_visible_changed();
            }
            self.request_show_osc();
        } else if self.osc_visible {
            self.osc_visible = false;
            self.osc_visible_changed();
        }
    }

    fn set_la_visible(&mut self, visible: bool) {
        if visible {
            if !self.la_visible {
                self.la_visible = true;
                self.la_visible_changed();
            }
            self.request_show_la();
        } else if self.la_visible {
            self.la_visible = false;
            self.la_visible_changed();
        }
    }

    fn set_mcu_visible(&mut self, visible: bool) {
        if visible {
            if !self.mcu_visible {
                self.mcu_visible = true;
                self.mcu_visible_changed();
            }
            self.request_show_mcu();
        } else if self.mcu_visible {
            self.mcu_visible = false;
            self.mcu_visible_changed();
        }
    }

    fn set_serial_mon_visible(&mut self, visible: bool) {
        if visible {
            if !self.serial_mon_visible {
                self.serial_mon_visible = true;
                self.serial_mon_visible_changed();
            }
            self.request_show_serial_mon();
        } else if self.serial_mon_visible {
            self.serial_mon_visible = false;
            self.serial_mon_visible_changed();
        }
    }

    fn set_terminal_visible(&mut self, visible: bool) {
        if visible {
            if !self.terminal_visible {
                self.terminal_visible = true;
                self.terminal_visible_changed();
            }
            self.request_show_terminal();
        } else if self.terminal_visible {
            self.terminal_visible = false;
            self.terminal_visible_changed();
        }
    }

    fn set_settings_visible(&mut self, visible: bool) {
        if visible {
            if !self.settings_visible {
                self.settings_visible = true;
                self.settings_visible_changed();
            }
            self.request_show_settings();
        } else if self.settings_visible {
            self.settings_visible = false;
            self.settings_visible_changed();
        }
    }

    fn set_circuit_settings_visible(&mut self, visible: bool) {
        if visible {
            if !self.circuit_settings_visible {
                self.circuit_settings_visible = true;
                self.circuit_settings_visible_changed();
            }
            self.request_show_circuit_settings();
        } else if self.circuit_settings_visible {
            self.circuit_settings_visible = false;
            self.circuit_settings_visible_changed();
        }
    }

    fn set_installer_visible(&mut self, visible: bool) {
        if visible {
            if !self.installer_visible {
                self.installer_visible = true;
                self.installer_visible_changed();
            }
            self.request_show_installer();
        } else if self.installer_visible {
            self.installer_visible = false;
            self.installer_visible_changed();
        }
    }

    #[qslot]
    fn show_about(&mut self) {
        self.set_about_visible(true);
    }

    #[qslot]
    fn show_osc(&mut self) {
        self.set_osc_visible(true);
    }

    #[qslot]
    fn show_la(&mut self) {
        self.set_la_visible(true);
    }

    #[qslot]
    fn show_mcu(&mut self) {
        self.set_mcu_visible(true);
    }

    #[qslot]
    fn show_serial_mon(&mut self) {
        self.set_serial_mon_visible(true);
    }

    #[qslot]
    fn show_terminal(&mut self) {
        self.set_terminal_visible(true);
    }

    #[qslot]
    fn show_settings(&mut self) {
        self.set_settings_visible(true);
    }

    #[qslot]
    fn show_circuit_settings(&mut self) {
        self.set_circuit_settings_visible(true);
    }

    #[qslot]
    fn show_installer(&mut self) {
        self.set_installer_visible(true);
    }

    #[qslot]
    fn new_window(&self) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let _ = std::process::Command::new(exe).arg("-noproject").spawn();
    }

    fn i18n_tick(&self) -> i32 {
        self.i18n_tick
    }

    #[qslot]
    fn translate(&self, source: String) -> String {
        cs_engine::i18n::tr(&source)
    }

    #[qslot]
    fn tr(&self, source: String) -> String {
        cs_engine::i18n::tr(&source)
    }

    #[qslot]
    fn reload_theme(&self) {
        macos_host::register_theme_sync(self);
        macos_host::schedule_apply_theme();
    }

    #[qslot]
    fn sync_theme(&mut self) {
        let is_dark = macos_host::current_theme_dark();
        if self.dark_theme != is_dark {
            self.dark_theme = is_dark;
            self.theme_changed();
        }
        if self.dark_titlebar != is_dark {
            self.dark_titlebar = is_dark;
            self.dark_titlebar_changed();
        }
    }

    #[qslot]
    fn reload_i18n(&mut self) {
        let s = cs_engine::settings::get();
        cs_engine::i18n::set_locale(&s.language);
        self.reload_theme();
        let mut font_changed = false;
        if self.font_family != s.font_name {
            self.font_family = s.font_name;
            font_changed = true;
        }
        if self.font_mono_family != s.editor_font_family {
            self.font_mono_family = s.editor_font_family;
            font_changed = true;
        }
        if font_changed {
            self.font_changed();
        }
        self.i18n_tick = self.i18n_tick.wrapping_add(1);
        self.i18n_tick_changed();
    }

    #[qslot]
    fn set_search_filter(&mut self, filter: String) {
        // Forwarded from QML; ComponentList.search is the real filter.
        let _ = filter;
    }

    #[qslot]
    fn focus_search_component(&mut self) {
        self.focus_search_requested();
    }

    #[qslot]
    fn suggest_folder_url(&self, preferred_path: String) -> String {
        let p = strip_file_url(&preferred_path);
        if !p.is_empty() {
            let path = std::path::Path::new(&p);
            if path.is_dir() {
                return path_to_folder_url(path);
            }
            if let Some(parent) = path.parent() {
                if parent.is_dir() {
                    return path_to_folder_url(parent);
                }
            }
        }

        let s = cs_engine::settings::get();
        if let Some(root) = s.last_project_dir.as_ref() {
            if !root.is_empty() && std::path::Path::new(root).is_dir() {
                return path_to_folder_url(std::path::Path::new(root));
            }
        }
        if let Some(first) = s.recent_projects.first() {
            if !first.is_empty() && std::path::Path::new(first).is_dir() {
                return path_to_folder_url(std::path::Path::new(first));
            }
        }

        if let Some(home) = dirs::home_dir() {
            return path_to_folder_url(&home);
        }

        String::new()
    }

    #[qslot]
    fn suggest_file_url(&self, path: String) -> String {
        let p = strip_file_url(&path);
        if p.is_empty() {
            return String::new();
        }
        path_to_folder_url(std::path::Path::new(&p))
    }

    #[qslot]
    fn path_from_url(&self, url: String) -> String {
        strip_file_url(&url)
    }

    #[qslot]
    fn request_close(&mut self) -> bool {
        self.flush_session();
        cs_engine::backup::end_session();
        true
    }

    // Shared borrow: showing the window re-enters QML property reads.
    #[qslot]
    fn install_native_chrome(&self) {
        macos_host::register_theme_sync(self);
        macos_host::apply_app_icon();
        macos_host::set_titlebar_dark(self.dark_titlebar);
        macos_host::setup_window();
    }

    /// macOS title-strip press: drag the main window, or zoom on a double-click.
    /// Windows drags through WM_NCHITTEST, so this is a no-op there.
    #[qslot]
    fn titlebar_mouse_down(&self) {
        macos_host::titlebar_mouse_down();
    }

    /// Points from the left edge to clear the traffic lights. 0 on other platforms.
    #[qslot]
    fn titlebar_leading_inset(&self) -> i32 {
        macos_host::titlebar_leading_inset()
    }

    #[qslot]
    fn initial_window_width(&self, avail_w: i32, avail_h: i32) -> i32 {
        cs_engine::settings::initial_window_size(avail_w, avail_h).0
    }

    #[qslot]
    fn initial_window_height(&self, avail_w: i32, avail_h: i32) -> i32 {
        cs_engine::settings::initial_window_size(avail_w, avail_h).1
    }

    #[qslot]
    fn parse_si(&self, val: String, unit: String) -> f64 {
        let trimmed = val.trim();
        if trimmed.is_empty() || !trimmed.chars().any(|c| c.is_ascii_digit()) {
            return f64::NAN;
        }
        cs_engine::units::parse_si(trimmed, &unit)
    }

    #[qslot]
    fn format_si_value(&self, val: f64, unit: String) -> String {
        let base_unit = cs_engine::units::base_unit_for(&unit);
        let s = cs_engine::units::format_si_precision(val, base_unit, 3);
        if !base_unit.is_empty() {
            s.strip_suffix(base_unit)
                .map(|r| r.trim().to_string())
                .unwrap_or(s)
        } else {
            s
        }
    }

    #[qslot]
    fn is_circuit_path(&self, path: String) -> bool {
        let p = strip_file_url(&path);
        std::path::Path::new(&p)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(cs_engine::compat::simulide::is_circuit_extension)
    }

    fn github_repo_url(&self) -> String {
        GITHUB_REPO_URL.to_string()
    }

    fn star_prompt_forced(&self) -> bool {
        star_prompt::is_forced()
    }

    fn star_prompt_visible(&self) -> bool {
        self.star_prompt_visible
    }

    #[qslot]
    fn record_app_launch(&mut self) -> bool {
        if self.star_prompt_recorded {
            return false;
        }
        self.star_prompt_recorded = true;
        if star_prompt::is_forced() {
            return true;
        }
        let now = star_prompt::now_unix_secs();
        let pending = settings::with(|s| s.star_prompt.status == StarPromptStatus::Pending);
        if !pending {
            return false;
        }
        settings::edit(|s| {
            star_prompt::record_launch(&mut s.star_prompt, now);
        });
        settings::with(|s| star_prompt::should_show(&s.star_prompt, now))
    }

    #[qslot]
    fn show_star_prompt(&mut self) {
        if self.star_prompt_visible {
            return;
        }
        let eligible = star_prompt::is_forced()
            || settings::with(|s| {
                star_prompt::should_show(&s.star_prompt, star_prompt::now_unix_secs())
            });
        if eligible {
            self.star_prompt_visible = true;
            self.star_prompt_visible_changed();
        }
    }

    #[qslot]
    fn accept_star_prompt(&mut self) {
        settings::edit(|s| star_prompt::mark_starred(&mut s.star_prompt));
        if self.star_prompt_visible {
            self.star_prompt_visible = false;
            self.star_prompt_visible_changed();
        }
    }

    #[qslot]
    fn snooze_star_prompt(&mut self) {
        let now = star_prompt::now_unix_secs();
        settings::edit(|s| star_prompt::mark_snoozed(&mut s.star_prompt, now));
        if self.star_prompt_visible {
            self.star_prompt_visible = false;
            self.star_prompt_visible_changed();
        }
    }

    #[qslot]
    fn dismiss_star_prompt(&mut self) {
        settings::edit(|s| star_prompt::mark_dismissed(&mut s.star_prompt));
        if self.star_prompt_visible {
            self.star_prompt_visible = false;
            self.star_prompt_visible_changed();
        }
    }
}

fn path_to_folder_url(path: &std::path::Path) -> String {
    let mut p = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = p.strip_prefix("//?/UNC/") {
        p = format!("//{rest}");
    } else if let Some(rest) = p.strip_prefix("//?/") {
        p = rest.to_string();
    }
    if p.starts_with('/') {
        format!("file://{p}")
    } else {
        format!("file:///{p}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_file_url() {
        assert_eq!(strip_file_url("/tmp/test.wav"), "/tmp/test.wav");
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(strip_file_url("file:///tmp/test.wav"), "/tmp/test.wav");
            assert_eq!(strip_file_url("   file:///tmp/foo   "), "/tmp/foo");
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(strip_file_url("file:///C:/tmp/test.wav"), "C:/tmp/test.wav");
            assert_eq!(strip_file_url("   file:///C:/tmp/foo   "), "C:/tmp/foo");
        }
    }

    #[test]
    fn test_path_to_folder_url() {
        let p = std::path::Path::new("/tmp/myproject");
        assert_eq!(path_to_folder_url(p), "file:///tmp/myproject");
    }

    #[test]
    fn test_suggest_file_url() {
        let app = App::default();
        assert_eq!(
            app.suggest_file_url("/tmp/board.sim2".into()),
            "file:///tmp/board.sim2"
        );
        assert_eq!(
            app.suggest_file_url("file:///tmp/main.c".into()),
            "file:///tmp/main.c"
        );
        assert_eq!(app.suggest_file_url("".into()), "");
    }

    #[test]
    fn test_suggest_folder_url_with_existing_path() {
        let app = App::default();
        let tmp = std::env::temp_dir();
        let url = app.suggest_folder_url(tmp.to_string_lossy().into_owned());
        assert!(url.starts_with("file://"));
    }

    #[test]
    fn test_parse_si_and_format_si_value() {
        let app = App::default();
        // Parsing tests
        assert!((app.parse_si("1k".into(), "V".into()) - 1000.0).abs() < 1e-12);
        assert!((app.parse_si("1 k".into(), "V".into()) - 1000.0).abs() < 1e-12);
        assert!((app.parse_si("1kV".into(), "V".into()) - 1000.0).abs() < 1e-12);
        assert!((app.parse_si("100m".into(), "s".into()) - 0.1).abs() < 1e-12);
        assert!((app.parse_si("100ms".into(), "s".into()) - 0.1).abs() < 1e-12);
        assert!((app.parse_si("10u".into(), "s".into()) - 1e-5).abs() < 1e-12);
        assert!((app.parse_si("10µs".into(), "s".into()) - 1e-5).abs() < 1e-12);
        assert!((app.parse_si("2.5".into(), "V".into()) - 2.5).abs() < 1e-12);
        assert!((app.parse_si("-500m".into(), "V".into()) - -0.5).abs() < 1e-12);
        assert!(app.parse_si("abc".into(), "V".into()).is_nan());
        assert!(app.parse_si("".into(), "V".into()).is_nan());

        // Formatting tests
        assert_eq!(app.format_si_value(1000.0, "V".into()), "1 k");
        assert_eq!(app.format_si_value(0.1, "s".into()), "100 m");
        assert_eq!(app.format_si_value(1e-5, "s".into()), "10 µ");
        assert_eq!(app.format_si_value(2.5, "V".into()), "2.5");
        assert_eq!(app.format_si_value(0.0, "V".into()), "0");
        assert_eq!(app.format_si_value(-0.5, "V".into()), "-500 m");
    }

    #[test]
    fn test_about_initial_state() {
        let app = App::default();
        assert!(!app.about_visible);
    }

    #[test]
    #[ignore = "requires dedicated Qt main-thread process (QT_QPA_PLATFORM=offscreen)"]
    fn test_system_theme_change_does_not_crash() {
        use qtbridge::QApp;

        let mut qapp = QApp::new();
        let target_dark = macos_host::apply_theme(&cs_engine::settings::get().theme);
        let opposite = if target_dark { "Light" } else { "Dark" };
        // Start with the opposite palette so reloading triggers ApplicationPaletteChange
        // while SystemPalette bindings read App.darkTheme.
        let _ = macos_host::apply_theme(opposite);
        qapp.register::<App>().load_qml(
            br#"
                import QtQuick
                import cs_app
                Item {
                    id: root
                    SystemPalette { id: appTheme }
                    property color btnColor: App.darkTheme ? appTheme.midlight : appTheme.mid
                    property int themeChanges: 0
                    Connections {
                        target: App
                        function onThemeChanged() {
                            root.themeChanges += 1
                        }
                    }
                    Connections {
                        target: Application.styleHints
                        function onColorSchemeChanged() {
                            App.reloadTheme()
                        }
                    }
                    Timer {
                        interval: 30
                        running: true
                        repeat: false
                        onTriggered: App.reloadTheme()
                    }
                    Timer {
                        interval: 100
                        running: true
                        repeat: false
                        onTriggered: App.reloadI18n()
                    }
                    Timer {
                        interval: 180
                        running: true
                        repeat: false
                        onTriggered: {
                            if (root.themeChanges < 1) {
                                Qt.exit(1)
                            } else {
                                Qt.quit()
                            }
                        }
                    }
                }
                "#,
        );
        let code = qapp.run();
        assert_eq!(code, 0);
        assert_eq!(macos_host::current_theme_dark(), target_dark);
    }
}
