//! Seek core: everything that makes search fast and accurate, with no UI.
//!
//! * [`index`]  – a compact struct-of-arrays file index (≈30 bytes + name per entry)
//! * [`search`] – parallel, cancellable fuzzy matching with a bitmask prefilter
//! * [`walk`]   – parallel filesystem walker (`FindFirstFileExW` large-fetch on Windows)
//! * [`content`] – inverted word index over PDF, DOCX, MD and source files
//! * [`engine`] – ties it together: cache, live watcher, apps, history, ranking

pub mod actions;
pub mod apps;
pub mod archive;
pub mod content;
pub mod drives;
pub mod engine;
pub mod format;
pub mod git;
pub mod history;
pub mod index;
pub mod legacy;
pub mod office;
pub mod persist;
pub mod policy;
pub mod preview;
pub mod rules;
pub mod search;
pub mod settings;
pub mod thumb;
pub mod types;
pub mod walk;

pub use engine::{Engine, Hit, SearchResponse, Status};
pub use settings::{Paths, Settings};
pub use types::{Kind, Scope};
