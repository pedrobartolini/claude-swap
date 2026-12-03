//! Backend of claude-swap, shared by the `claude-swap` terminal UI and the
//! `claude-swap-gui` desktop app.
//!
//! Nothing in here knows about a frontend. State lives in [`Manager`]; slow
//! work (network calls, the process check) comes out as plain blocking
//! functions or job values ([`UpdateJob`], [`PendingLogin::complete`],
//! [`claude::is_running`]) that each frontend runs on its own threads and
//! feeds back in.

pub mod claude;
pub mod format;
pub mod manager;
pub mod oauth;
pub mod store;
pub mod usage;
pub mod util;

pub use manager::Event;
pub use manager::Live;
pub use manager::Manager;
pub use manager::UpdateJob;
pub use manager::UpdateReport;
pub use manager::Usage;
pub use oauth::NewAccount;
pub use oauth::PendingLogin;
pub use store::AuthState;
pub use store::Profile;
pub use usage::UsageInfo;
pub use usage::Window;
