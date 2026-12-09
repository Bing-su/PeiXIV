//! Generated FFXIV client bindings.

mod generated;
pub mod ko;

pub use generated::{layouts, symbols};

#[cfg(target_pointer_width = "64")]
pub use generated::native;
