//! Browser console surface: session cookies, the login page, and form decoding.

mod auth_form;
mod form;
mod login_page;
mod session;
mod spa_paths;

pub use form::*;
pub use login_page::*;
pub use session::*;
pub(crate) use spa_paths::*;
