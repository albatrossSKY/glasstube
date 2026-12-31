pub mod discord;
pub mod jam;
pub mod scrobble;
pub mod updater;

pub use discord::{DiscordRpcClient, DiscordStatus};
pub use jam::{JamIncoming, JamManager, JamWireMessage};
pub use scrobble::{ScrobbleManager, ScrobbleTrack, compute_lastfm_sig};
pub use updater::{DEFAULT_RELEASE_REPO, check_github_release, is_newer_semver};
