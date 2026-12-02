//! The settings modal's About tab: its links (and the log file's), the
//! textures of Stev's logo and the VST Compatible logo, and (macOS) the
//! update check's progress, which the frame steps
//! (`Display::sync_update_check`). The app menu's About and Check for
//! Updates items open this tab (`view/appkit.rs`). Drawing and the hit-test
//! are `rendering/modals/settings.rs`. See `030-ui-design.md` § Settings
//! modal and `archive/330-macos-app.md` § The About tab.

use std::cell::OnceCell;
use std::ffi::OsStr;
use std::process::Command;

use crossbeam_channel::{Receiver, TryRecvError};
use egui::{ColorImage, Context, TextureHandle, TextureOptions, Vec2, vec2};
use log::warn;

use crate::core::logging::log_path;
use crate::core::paths::logs_dir;
use crate::core::update_check::{UpdateCheck, start_update_check};

use crate::view::display::Display;

/// Whether the About tab offers Check for updates: only on macOS, the one
/// platform a binary ships for. Everything else about the check compiles on
/// every platform; this decides whether its button is drawn, hit and keyed.
pub(in crate::view::display) const UPDATE_CHECK: bool = cfg!(target_os = "macos");

/// A logo pre-rendered to raw, unpremultiplied RGBA by
/// `scripts/make-logos.sh`, because egui can't draw SVG: its files, one per
/// variant and scale, each variant's 1x then its 2x.
pub(in crate::view::display) struct LogoArt<const N: usize> {
    /// The texture's name.
    name: &'static str,
    /// The height in points, as the script renders it; the width follows
    /// the logo's aspect and is read back from a file's length.
    height: usize,
    /// The files: even indices at 1x, odd at 2x.
    rgba: [&'static [u8]; N],
}

impl<const N: usize> LogoArt<N> {
    /// The size in points: the first 1x file's.
    const fn size(&self) -> Vec2 {
        vec2(
            (self.rgba[0].len() / (4 * self.height)) as f32,
            self.height as f32,
        )
    }
}

/// Stev's logo, the robin, at 1x and 2x. One variant serves both themes:
/// its background is transparent and its grey lines read on dark and light
/// alike.
const STEV_LOGO: LogoArt<2> = LogoArt {
    name: "stev-logo",
    height: 64,
    rgba: [
        include_bytes!("../../../../assets/logo/stev@1x.rgba"),
        include_bytes!("../../../../assets/logo/stev@2x.rgba"),
    ],
};

/// The VST Compatible logo: the standard (a black box) at 1x and 2x, then
/// the negative (a white box) at 1x and 2x. On a dark background the
/// standard's black box sits quietly; on a light one the negative's white
/// box does.
const VST_LOGO: LogoArt<4> = LogoArt {
    name: "vst-compatible-logo",
    height: 48,
    rgba: [
        include_bytes!("../../../../docs/images/vst/VST_Compatible_Logo_Steinberg@1x.rgba"),
        include_bytes!("../../../../docs/images/vst/VST_Compatible_Logo_Steinberg@2x.rgba"),
        include_bytes!(
            "../../../../docs/images/vst/VST_Compatible_Logo_Steinberg_negative@1x.rgba"
        ),
        include_bytes!(
            "../../../../docs/images/vst/VST_Compatible_Logo_Steinberg_negative@2x.rgba"
        ),
    ],
};

/// Stev's logo's size in points.
pub(in crate::view::display) const STEV_LOGO_SIZE: Vec2 = STEV_LOGO.size();

/// The VST Compatible logo's size in points.
pub(in crate::view::display) const VST_LOGO_SIZE: Vec2 = VST_LOGO.size();

/// Stev's website.
const WEBSITE_URL: &str = "https://stevmidi.com";

/// Stev's repository.
const REPOSITORY_URL: &str = "https://github.com/stevmidi/stev";

/// The README's AI agents section: setting up Claude Desktop and other
/// clients.
const AGENT_SETUP_URL: &str = "https://github.com/stevmidi/stev#ai-agents-experimental";

/// A link the About tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AboutLink {
    /// stevmidi.com.
    Website,
    /// The GitHub repository.
    Repository,
    /// A newer release's page, once a check found one.
    Release,
    /// This run's log file, shown in the file manager.
    Log,
    /// The README's client setup, from the AI tab: for every client but
    /// Claude Code, whose command the tab shows.
    AgentSetup,
}

impl AboutLink {
    /// The links always shown, in their rows' order.
    pub(in crate::view::display) const LISTED: [AboutLink; 3] =
        [AboutLink::Website, AboutLink::Repository, AboutLink::Log];

    /// The text a listed link reads as.
    pub(in crate::view::display) fn label(self) -> &'static str {
        match self {
            AboutLink::Website => "stevmidi.com",
            AboutLink::Repository => "github.com/stevmidi/stev",
            AboutLink::Release => "View the release",
            AboutLink::Log if cfg!(target_os = "macos") => "Show log in Finder",
            AboutLink::Log => "Show log folder",
            AboutLink::AgentSetup => "Claude Desktop and other clients: see the README",
        }
    }
}

/// Where the update check stands.
#[derive(Default)]
pub(in crate::view::display) enum UpdateState {
    /// Not asked for since launch.
    #[default]
    Idle,
    /// Asked for; the next frame starts it.
    Requested,
    /// Running on the `"update-check"` thread; its answer arrives here.
    Checking(Receiver<UpdateCheck>),
    /// Answered.
    Done(UpdateCheck),
}

/// A logo's textures, each loaded the first time it is drawn, in its
/// [`LogoArt::rgba`] order.
pub(in crate::view::display) struct Logo<const N: usize> {
    /// What it draws.
    art: &'static LogoArt<N>,
    /// The loaded textures.
    textures: [OnceCell<TextureHandle>; N],
}

impl<const N: usize> Logo<N> {
    /// A logo of `art`, nothing loaded yet.
    fn new(art: &'static LogoArt<N>) -> Self {
        Self {
            art,
            textures: [const { OnceCell::new() }; N],
        }
    }

    /// The texture of `variant` at `hidpi` (2x) or 1x.
    fn texture(&self, ctx: &Context, variant: usize, hidpi: bool) -> &TextureHandle {
        let idx = 2 * variant + usize::from(hidpi);
        self.textures[idx].get_or_init(|| {
            let rgba = self.art.rgba[idx];
            let height = self.art.height * (1 + usize::from(hidpi));
            let image =
                ColorImage::from_rgba_unmultiplied([rgba.len() / (4 * height), height], rgba);
            ctx.load_texture(self.art.name, image, TextureOptions::LINEAR)
        })
    }
}

impl Logo<2> {
    /// Stev's logo at `hidpi` (2x) or 1x.
    pub(in crate::view::display) fn stev(&self, ctx: &Context, hidpi: bool) -> &TextureHandle {
        self.texture(ctx, 0, hidpi)
    }
}

impl Logo<4> {
    /// The VST Compatible logo for a `dark` or light background at `hidpi`
    /// (2x) or 1x.
    pub(in crate::view::display) fn vst(
        &self,
        ctx: &Context,
        dark: bool,
        hidpi: bool,
    ) -> &TextureHandle {
        self.texture(ctx, usize::from(!dark), hidpi)
    }
}

/// The About tab's state. Session-only.
pub(in crate::view::display) struct AboutTab {
    /// The update check's progress.
    pub(in crate::view::display) update: UpdateState,
    /// Stev's logo.
    pub(in crate::view::display) stev_logo: Logo<2>,
    /// The VST Compatible logo.
    pub(in crate::view::display) vst_logo: Logo<4>,
}

impl Default for AboutTab {
    fn default() -> Self {
        Self {
            update: UpdateState::default(),
            stev_logo: Logo::new(&STEV_LOGO),
            vst_logo: Logo::new(&VST_LOGO),
        }
    }
}

impl AboutTab {
    /// Whether a check is asked for or running — the button reads
    /// "Checking…" and takes no press.
    pub(in crate::view::display) fn is_checking(&self) -> bool {
        matches!(
            self.update,
            UpdateState::Requested | UpdateState::Checking(_)
        )
    }

    /// Asks for a check, unless one is already running.
    pub(in crate::view::display) fn request_check(&mut self) {
        if !self.is_checking() {
            self.update = UpdateState::Requested;
        }
    }

    /// The page of the newer release a check found.
    pub(in crate::view::display) fn release_url(&self) -> Option<&str> {
        match &self.update {
            UpdateState::Done(UpdateCheck::Available { url, .. }) => Some(url),
            _ => None,
        }
    }
}

/// The platform's opener: hands a URL to the browser, or a folder to the
/// file manager, and exits at once, so it is left to finish on its own.
const OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else if cfg!(target_os = "windows") {
    "explorer"
} else {
    "xdg-open"
};

/// Runs the opener with `args`.
fn open_with(args: &[&OsStr]) {
    if let Err(err) = Command::new(OPENER).args(args).spawn() {
        warn!("couldn't open {args:?}: {err}");
    }
}

/// Shows this run's log file: selected in a Finder window on macOS
/// (`open -R`), its folder opened elsewhere.
fn show_log() {
    if cfg!(target_os = "macos") {
        open_with(&[OsStr::new("-R"), log_path().as_os_str()]);
    } else {
        open_with(&[logs_dir().as_os_str()]);
    }
}

impl Display {
    /// Opens `link`: a page in the browser, or the log file in Finder.
    pub(in crate::view::display) fn open_about_link(&self, link: AboutLink) {
        let url = match link {
            AboutLink::Website => WEBSITE_URL,
            AboutLink::Repository => REPOSITORY_URL,
            AboutLink::AgentSetup => AGENT_SETUP_URL,
            AboutLink::Release => match self.settings.about.release_url() {
                Some(url) => url,
                None => return,
            },
            AboutLink::Log => return show_log(),
        };
        open_with(&[OsStr::new(url)]);
    }

    /// Once a frame: starts an asked-for update check, and takes a running
    /// one's answer when it arrives. The check wakes the frame itself.
    pub(in crate::view::display) fn sync_update_check(&mut self, ctx: &Context) {
        let update = &mut self.settings.about.update;
        match update {
            UpdateState::Requested => {
                *update = UpdateState::Checking(start_update_check(ctx.clone()))
            }
            UpdateState::Checking(rx) => match rx.try_recv() {
                Ok(result) => *update = UpdateState::Done(result),
                Err(TryRecvError::Disconnected) => *update = UpdateState::Done(UpdateCheck::Failed),
                Err(TryRecvError::Empty) => {}
            },
            UpdateState::Idle | UpdateState::Done(_) => {}
        }
    }
}
