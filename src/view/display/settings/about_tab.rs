//! The settings modal's About tab: its links (and the log file's), the textures of
//! Stev's logo and the VST Compatible logo, and (macOS) the update check's progress, which the frame steps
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

/// The logo's height in points, as `scripts/make-vst-logo.sh` renders it.
const VST_LOGO_HEIGHT: usize = 48;

/// The logo's raw RGBA, one per variant and scale, in [`VstLogo::textures`]
/// order: the standard (a black box) at 1x and 2x, then the negative (a white
/// box) at 1x and 2x.
const VST_LOGO_RGBA: [&[u8]; 4] = [
    include_bytes!("../../../../docs/images/vst/VST_Compatible_Logo_Steinberg@1x.rgba"),
    include_bytes!("../../../../docs/images/vst/VST_Compatible_Logo_Steinberg@2x.rgba"),
    include_bytes!("../../../../docs/images/vst/VST_Compatible_Logo_Steinberg_negative@1x.rgba"),
    include_bytes!("../../../../docs/images/vst/VST_Compatible_Logo_Steinberg_negative@2x.rgba"),
];

/// The logo's size in points: its 1x file's, whose width is read back from
/// the file's length.
pub(in crate::view::display) const VST_LOGO_SIZE: Vec2 = vec2(
    (VST_LOGO_RGBA[0].len() / (4 * VST_LOGO_HEIGHT)) as f32,
    VST_LOGO_HEIGHT as f32,
);

/// Stev's logo's side in points (it is square), as
/// `scripts/make-stev-logo.sh` renders it.
const STEV_LOGO_SIDE: usize = 64;

/// Stev's logo's raw RGBA at 1x and 2x. One variant serves both themes: its
/// background is transparent and its grey lines read on dark and light alike.
const STEV_LOGO_RGBA: [&[u8]; 2] = [
    include_bytes!("../../../../assets/logo/stev@1x.rgba"),
    include_bytes!("../../../../assets/logo/stev@2x.rgba"),
];

/// Stev's logo's size in points.
pub(in crate::view::display) const STEV_LOGO_SIZE: Vec2 =
    vec2(STEV_LOGO_SIDE as f32, STEV_LOGO_SIDE as f32);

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

/// Loads `rgba`, `height` pixels high, into `cell` as the texture `name`
/// the first time it is asked for.
fn logo_texture<'a>(
    cell: &'a OnceCell<TextureHandle>,
    ctx: &Context,
    name: &str,
    rgba: &[u8],
    height: usize,
) -> &'a TextureHandle {
    cell.get_or_init(|| {
        let image = ColorImage::from_rgba_unmultiplied([rgba.len() / (4 * height), height], rgba);
        ctx.load_texture(name, image, TextureOptions::LINEAR)
    })
}

/// Stev's logo's textures, each loaded the first time it is drawn, in
/// [`STEV_LOGO_RGBA`] order.
#[derive(Default)]
pub(in crate::view::display) struct StevLogo {
    /// The loaded textures.
    textures: [OnceCell<TextureHandle>; 2],
}

impl StevLogo {
    /// The texture at `hidpi` (2x) or 1x.
    pub(in crate::view::display) fn texture(&self, ctx: &Context, hidpi: bool) -> &TextureHandle {
        let idx = usize::from(hidpi);
        let height = STEV_LOGO_SIDE * (1 + idx);
        logo_texture(
            &self.textures[idx],
            ctx,
            "stev-logo",
            STEV_LOGO_RGBA[idx],
            height,
        )
    }
}

/// The VST Compatible logo's textures, each loaded the first time it is
/// drawn, in [`VST_LOGO_RGBA`] order.
#[derive(Default)]
pub(in crate::view::display) struct VstLogo {
    /// The loaded textures.
    textures: [OnceCell<TextureHandle>; 4],
}

impl VstLogo {
    /// The texture for a dark (`dark`) or light background at `hidpi` (2x)
    /// or 1x. On a dark background the standard logo's black box sits
    /// quietly; on a light one the negative's white box does.
    pub(in crate::view::display) fn texture(
        &self,
        ctx: &Context,
        dark: bool,
        hidpi: bool,
    ) -> &TextureHandle {
        let idx = 2 * usize::from(!dark) + usize::from(hidpi);
        let height = VST_LOGO_HEIGHT * (1 + usize::from(hidpi));
        logo_texture(
            &self.textures[idx],
            ctx,
            "vst-compatible-logo",
            VST_LOGO_RGBA[idx],
            height,
        )
    }
}

/// The About tab's state. Session-only.
#[derive(Default)]
pub(in crate::view::display) struct AboutTab {
    /// The update check's progress.
    pub(in crate::view::display) update: UpdateState,
    /// Stev's logo.
    pub(in crate::view::display) stev_logo: StevLogo,
    /// The VST Compatible logo.
    pub(in crate::view::display) logo: VstLogo,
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
