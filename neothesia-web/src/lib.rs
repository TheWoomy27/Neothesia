//! Browser build of the neothesia renderer.
//!
//! It only draws. Song position, piano input and sound live in `neothesia-remote`,
//! and `www/app.js` feeds them in here.

#[cfg(target_family = "wasm")]
mod view;
