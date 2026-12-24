//! What a plugin and the shell say to each other: the manifest, the tree of elements, the difference between two trees,
//! and the wire they go over. Must never know QuickJS, GPUI or Wayland; both ends depend on it.
//!
//! WP 4A fills it in from `docs/research/plugins.md`. A plugin describes, and the shell draws that with its own
//! controls into the same roles, also when a plugin replaces a whole part of the shell.
#![warn(missing_docs)]
